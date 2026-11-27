//! JSON 语法交给事件解析库；这里只维护 Dever 的节点、重复键与资源合同。

mod read;
mod write;

use crate::collection::Map;
pub use read::parse;
pub(crate) use read::shape;
pub(crate) use read::trusted_shape;
pub use write::stringify;

// 显式文档沿用 256 层；不透明 Json 与外部 wire 仍限定为 64 层。
pub const MAX_DEPTH: usize = 256;

pub fn property(nodes: &[Value], id: i64, name: &str) -> Option<i64> {
    let Value::Object(members) = nodes.get(usize::try_from(id).ok()?)? else {
        return None;
    };
    members.get(name).copied()
}

pub fn element(nodes: &[Value], id: i64, index: i64) -> Option<i64> {
    let Value::Array(children) = nodes.get(usize::try_from(id).ok()?)? else {
        return None;
    };
    children.get(usize::try_from(index).ok()?).copied()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Null,
    Boolean(bool),
    Number(String),
    String(String),
    Array(Vec<i64>),
    Object(Map<String, i64>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    pub values: usize,
    pub depth: usize,
}

#[derive(Debug, PartialEq)]
pub struct ParseError {
    pub position: i64,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(output, "JSON at {}: {}", self.position, self.message)
    }
}

#[derive(Debug, PartialEq)]
pub struct WriteError {
    pub node: i64,
    pub message: String,
}
