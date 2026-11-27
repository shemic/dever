//! 表达式树、字面量原文及树深度。
//! path 只识别静态名称链；字段链的含义由语义阶段解析。

use crate::syntax::source::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum Literal {
    /// 保留原文，避免在尚未知道 Int/Decimal/Float 类型时损失精度。
    Number(String),
    Text(String),
    Bool(bool),
    Null,
}

#[derive(Clone, Debug)]
pub struct Expression {
    pub kind: ExpressionKind,
    pub span: Span,
    pub depth: usize,
}

#[derive(Clone, Debug)]
pub enum ExpressionKind {
    Rule(Box<super::Rule>),
    Loop(Box<super::Loop>),
    Channel(Box<super::TypeRef>, Box<Expression>),
    Literal(Literal),
    Name(String),
    Field(Box<Expression>, String),
    Call(Box<Expression>, Vec<Expression>),
    Unary(String, Box<Expression>),
    Binary(String, Box<Expression>, Box<Expression>),
    List(Vec<Expression>),
    Map(Vec<(Expression, Expression)>),
    Record(String, Vec<(String, Expression)>),
}

impl ExpressionKind {
    pub fn depth(&self) -> usize {
        1 + match self {
            Self::Rule(r) => r
                .rows
                .iter()
                .flat_map(|row| row.results.iter().flatten())
                .map(|e| e.depth)
                .max()
                .unwrap_or(0),
            Self::Loop(l) => l
                .rows
                .iter()
                .flat_map(|r| {
                    r.value
                        .iter()
                        .chain(r.guard.iter().map(|(g, _)| g))
                        .chain(r.fold.iter().map(|f| &f.seed))
                })
                .map(|v| v.depth)
                .max()
                .unwrap_or(0)
                .max(l.source.depth),
            Self::Literal(_) | Self::Name(_) => 0,
            Self::Field(value, _) | Self::Unary(_, value) | Self::Channel(_, value) => value.depth,
            Self::Binary(_, left, right) => left.depth.max(right.depth),
            Self::Call(target, values) => target
                .depth
                .max(values.iter().map(|value| value.depth).max().unwrap_or(0)),
            Self::List(values) => values.iter().map(|value| value.depth).max().unwrap_or(0),
            Self::Map(values) => values
                .iter()
                .map(|(key, value)| key.depth.max(value.depth))
                .max()
                .unwrap_or(0),
            Self::Record(_, fields) => fields
                .iter()
                .map(|(_, value)| value.depth)
                .max()
                .unwrap_or(0),
        }
    }
}

impl Expression {
    pub fn data_read(&self) -> Option<&str> {
        let ExpressionKind::Field(owner, method) = &self.kind else {
            return None;
        };
        if !matches!(
            method.as_str(),
            "get" | "first" | "count" | "exists" | "page" | "list" | "cursor" | "stream"
        ) {
            return None;
        }
        fn is_data(value: &Expression) -> bool {
            matches!(&value.kind, ExpressionKind::Name(n) | ExpressionKind::Field(_, n) if n == "data")
        }
        (is_data(owner)
            || matches!(&owner.kind, ExpressionKind::Field(parent, _) if is_data(parent)))
        .then_some(method)
    }

    pub fn path(&self) -> Option<String> {
        match &self.kind {
            ExpressionKind::Name(name) => Some(name.clone()),
            ExpressionKind::Field(base, field) => Some(format!("{}.{}", base.path()?, field)),
            _ => None,
        }
    }
}
