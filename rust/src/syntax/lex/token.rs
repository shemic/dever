//! 词法项及其原始源码范围。
//! 换行作为语法边界保留，End 使解析器不会越过输入末尾。

use crate::syntax::source::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Name(String),
    Number(String),
    Text(String),
    Symbol(&'static str),
    Newline,
    Invalid,
    End,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub kind: Kind,
    pub span: Span,
}
