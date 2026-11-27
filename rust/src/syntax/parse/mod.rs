//! 同一游标解析签名、表达式和表格；错误定义不产生可执行占位节点。

mod declaration;
mod expression;
mod external;
mod flow;
mod iteration;
mod job;
mod rule;
mod types;

use crate::syntax::ast::Declaration;
use crate::syntax::diagnostic::Diagnostic;
use crate::syntax::lex::token::{Kind, Token};
use crate::syntax::source::Span;

const MAX_DEPTH: usize = 128;

pub struct Parsed {
    pub declarations: Vec<Declaration>,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn parse(tokens: Vec<Token>) -> Parsed {
    let mut parser = Parser {
        tokens,
        cursor: 0,
        depth: 0,
        block_depth: None,
    };
    let mut result = Parsed {
        declarations: Vec::new(),
        diagnostics: Vec::new(),
    };
    parser.lines();
    while parser.current().kind != Kind::End {
        match parser.declaration() {
            Ok(declaration) => result.declarations.push(declaration),
            Err(error) => {
                result.diagnostics.push(error);
                parser.recover();
            }
        }
        parser.lines();
    }
    result
}

struct Parser {
    tokens: Vec<Token>,
    cursor: usize,
    depth: usize,
    block_depth: Option<usize>,
}

impl Parser {
    fn current(&self) -> &Token {
        &self.tokens[self.cursor]
    }
    fn previous(&self) -> Span {
        self.tokens[self.cursor - 1].span
    }

    fn take(&mut self) -> Token {
        let token = &mut self.tokens[self.cursor];
        let value = Token {
            kind: std::mem::replace(&mut token.kind, Kind::End),
            span: token.span,
        };
        if value.kind != Kind::End {
            self.cursor += 1;
        }
        value
    }

    fn is(&self, spelling: &str) -> bool {
        match &self.current().kind {
            Kind::Symbol(value) => *value == spelling,
            Kind::Name(value) => value == spelling,
            _ => false,
        }
    }

    fn eat(&mut self, spelling: &str) -> bool {
        if self.is(spelling) {
            self.take();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, spelling: &str) -> Result<Span, Diagnostic> {
        if self.eat(spelling) {
            Ok(self.previous())
        } else {
            Err(self.error(format!("expected '{spelling}'")))
        }
    }

    fn name(&mut self) -> Result<(String, Span), Diagnostic> {
        match self.take() {
            Token {
                kind: Kind::Name(name),
                span,
            } => Ok((name, span)),
            token => Err(Diagnostic::new("P001", "expected a name", token.span)),
        }
    }

    fn path(&mut self) -> Result<(String, Span), Diagnostic> {
        let (mut name, start) = self.name()?;
        while self.eat(".") {
            name.push('.');
            name.push_str(&self.name()?.0);
        }
        Ok((name, start.through(self.previous())))
    }

    fn lines(&mut self) {
        while self.current().kind == Kind::Newline {
            self.take();
        }
    }

    fn line_end(&self) -> Result<(), Diagnostic> {
        if matches!(self.current().kind, Kind::Newline | Kind::End) {
            Ok(())
        } else {
            Err(self.error("expected a newline"))
        }
    }

    fn separator(&mut self, close: &str) -> Result<(), Diagnostic> {
        if self.eat(",") || self.current().kind == Kind::Newline {
            self.lines();
            Ok(())
        } else if self.is(close) {
            Ok(())
        } else {
            Err(self.error(format!("expected separator or '{close}'")))
        }
    }

    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new("P001", message, self.current().span)
    }

    // 只在后续行中识别完整定义的起点；不补齐错误定义的参数、结果或函数体。
    fn recover(&mut self) {
        self.depth = 0;
        while self.current().kind != Kind::End {
            if self.current().kind == Kind::Newline {
                self.lines();
                if self.is("type")
                    || self.is("const")
                    || self.is("setting")
                    || self.is("rule")
                    || self.is("flow")
                    || self.is("loop")
                    || self.is("cmd")
                    || self.signature_ahead()
                {
                    return;
                }
            } else {
                self.take();
            }
        }
    }

    fn signature_ahead(&self) -> bool {
        let remaining = &self.tokens[self.cursor..];
        if !matches!(remaining[0].kind, Kind::Name(_))
            || !matches!(
                remaining.get(1).map(|token| &token.kind),
                Some(Kind::Symbol("("))
            )
        {
            return false;
        }
        let mut depth = 0;
        for (index, token) in remaining.iter().enumerate().skip(1) {
            match token.kind {
                Kind::Symbol("(") => depth += 1,
                Kind::Symbol(")") => {
                    depth -= 1;
                    if depth == 0 {
                        return matches!(
                            remaining.get(index + 1).map(|token| &token.kind),
                            Some(Kind::Symbol("("))
                        );
                    }
                }
                Kind::End => return false,
                _ => {}
            }
        }
        false
    }
}
