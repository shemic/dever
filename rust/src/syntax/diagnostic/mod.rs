//! 携带稳定错误码、说明及原文件范围。
//! 显示位置由对应 Source 计算，诊断本身不猜测文件或行号。

use crate::syntax::source::{Source, Span};
use std::fmt;

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub related: Vec<(Span, String)>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, span: Span) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            related: Vec::new(),
        }
    }

    pub fn render(&self, source: &Source) -> String {
        let (line, column) = source.position(self.span.start);
        format!(
            "{}:{line}:{column}: {}: {}",
            source.path.display(),
            self.code,
            self.message
        )
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(output, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Diagnostic {}
