//! 按优先级解析表达式及后缀链。
//! 同时限制解析递归和最终树深度，防止迭代构造绕过树的深度边界。

use super::{MAX_DEPTH, Parser};
use crate::syntax::ast::*;
use crate::syntax::diagnostic::Diagnostic;
use crate::syntax::lex::token::Kind;

impl Parser {
    pub(super) fn expression(&mut self, minimum: u8) -> Result<Expression, Diagnostic> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Diagnostic::new(
                "P009",
                "expression nesting is too deep",
                self.current().span,
            ));
        }
        let mut left = self.atom()?;
        loop {
            let operator = match &self.current().kind {
                Kind::Symbol(value) => *value,
                Kind::Name(value) => value.as_str(),
                _ => break,
            };
            let priority = match operator {
                "or" => 1,
                "and" => 2,
                "==" | "!=" | "<" | "<=" | ">" | ">=" => 3,
                "+" | "-" => 4,
                "*" | "/" | "//" | "%" => 5,
                _ => break,
            };
            if priority < minimum {
                break;
            }
            let operator = operator.to_owned();
            self.take();
            // 右侧提高最低优先级，使同级二元运算保持左结合。
            let right = self.operand(priority + 1)?;
            let span = left.span.through(right.span);
            let depth = left.depth.max(right.depth) + 1;
            if depth > MAX_DEPTH {
                return Err(Diagnostic::new("P009", "expression tree is too deep", span));
            }
            left = Expression {
                kind: ExpressionKind::Binary(operator, Box::new(left), Box::new(right)),
                span,
                depth,
            };
        }
        self.depth -= 1;
        Ok(left)
    }

    fn operand(&mut self, minimum: u8) -> Result<Expression, Diagnostic> {
        let depth = self.block_depth;
        if depth == Some(self.depth) {
            self.block_depth = Some(self.depth + 1);
        }
        let value = self.expression(minimum);
        self.block_depth = depth;
        value
    }

    fn atom(&mut self) -> Result<Expression, Diagnostic> {
        let token = self.take();
        let start = token.span;
        let kind = match token.kind {
            Kind::Number(value) => ExpressionKind::Literal(Literal::Number(value)),
            Kind::Text(value) => ExpressionKind::Literal(Literal::Text(value)),
            Kind::Name(value) if value == "true" || value == "false" => {
                ExpressionKind::Literal(Literal::Bool(value == "true"))
            }
            Kind::Name(value) if value == "rule" => {
                ExpressionKind::Rule(Box::new(self.inline_rule()?))
            }
            Kind::Name(value) if value == "loop" => {
                let l = self.block_loop(&[""])?;
                if l.rows.len() != 1 || l.rows[0].output.as_deref() != Some("") {
                    return Err(self.error("inline loop requires one unnamed aggregate"));
                }
                ExpressionKind::Loop(Box::new(l))
            }
            Kind::Name(value) if value == "null" => ExpressionKind::Literal(Literal::Null),
            Kind::Name(value) if value == "not" => {
                ExpressionKind::Unary(value, Box::new(self.operand(6)?))
            }
            Kind::Symbol("-") => ExpressionKind::Unary("-".into(), Box::new(self.operand(6)?)),
            Kind::Name(value) if value == "channel" && self.eat("<") => {
                let element = self.type_ref()?;
                self.expect(">")?;
                self.expect("(")?;
                let capacity = self.expression(0)?;
                self.expect(")")?;
                ExpressionKind::Channel(Box::new(element), Box::new(capacity))
            }
            Kind::Name(value) => ExpressionKind::Name(value),
            Kind::Symbol("(") => {
                self.lines();
                let expression = self.expression(0)?;
                self.lines();
                self.expect(")")?;
                return self.postfix(expression);
            }
            Kind::Symbol("[") => ExpressionKind::List(self.arguments("]")?),
            Kind::Symbol("{") => {
                self.lines();
                let mut entries = Vec::new();
                while !self.is("}") {
                    let key = self.expression(0)?;
                    self.expect("=")?;
                    entries.push((key, self.expression(0)?));
                    self.separator("}")?;
                }
                self.expect("}")?;
                ExpressionKind::Map(entries)
            }
            _ => return Err(Diagnostic::new("P001", "expected an expression", start)),
        };
        let depth = kind.depth();
        if depth > MAX_DEPTH {
            return Err(Diagnostic::new(
                "P009",
                "expression tree is too deep",
                start,
            ));
        }
        self.postfix(Expression {
            kind,
            span: start.through(self.previous()),
            depth,
        })
    }

    fn postfix(&mut self, mut expression: Expression) -> Result<Expression, Diagnostic> {
        loop {
            let start = expression.span;
            let kind = if self.eat(".") {
                ExpressionKind::Field(Box::new(expression), self.name()?.0)
            } else if self.eat("(") {
                let arguments = match expression.data_read() {
                    Some(method) => self.read_arguments(method)?,
                    None => self.arguments(")")?,
                };
                ExpressionKind::Call(Box::new(expression), arguments)
            } else if self.block_depth != Some(self.depth)
                && self.is("{")
                && let Some(name) = expression.path()
            {
                self.take();
                self.lines();
                let mut fields = Vec::new();
                while !self.is("}") {
                    let name = self.name()?.0;
                    self.expect("=")?;
                    fields.push((name, self.expression(0)?));
                    self.separator("}")?;
                }
                self.expect("}")?;
                ExpressionKind::Record(name, fields)
            } else {
                break;
            };
            let depth = kind.depth();
            if depth > MAX_DEPTH {
                return Err(Diagnostic::new(
                    "P009",
                    "expression tree is too deep",
                    start,
                ));
            }
            expression = Expression {
                kind,
                span: start.through(self.previous()),
                depth,
            };
        }
        Ok(expression)
    }

    // 查询在语法边界整理成静态选项，后续与 REST 共用同一个 SQL 检查器。
    fn read_arguments(&mut self, method: &str) -> Result<Vec<Expression>, Diagnostic> {
        self.lines();
        let start = self.current().span;
        let mut entries = Vec::new();
        while !self.is(")") {
            if self.is("{") {
                return Err(self.error("write the data condition directly, without a query block"));
            }
            let arg = self.expression(0)?;
            let span = arg.span;
            let (key, value) = if self.eat("=") {
                if !matches!(&arg.kind, ExpressionKind::Name(n) if n != "where") {
                    return Err(
                        self.error("expected a named query option; write the condition first")
                    );
                }
                (arg, self.expression(0)?)
            } else {
                if !entries.is_empty() {
                    return Err(self.error("the query condition must be the first argument"));
                }
                let condition = match &arg.kind {
                    ExpressionKind::Binary(..) | ExpressionKind::Unary(..) => true,
                    ExpressionKind::Call(target, _) => {
                        matches!(&target.kind,
                        ExpressionKind::Name(n) if matches!(n.as_str(), "in" | "between" | "ifSet" | "startsWith" | "endsWith"))
                            || matches!(&target.kind, ExpressionKind::Field(field,n) if n == "contains" && matches!(field.kind, ExpressionKind::Name(_)))
                    }
                    _ => false,
                };
                if method == "get" && !condition {
                    self.separator(")")?;
                    self.expect(")")?;
                    return Ok(vec![arg]);
                }
                (
                    Expression {
                        kind: ExpressionKind::Name("where".into()),
                        span,
                        depth: 1,
                    },
                    arg,
                )
            };
            entries.push((key, value));
            self.separator(")")?;
        }
        self.expect(")")?;
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let kind = ExpressionKind::Map(entries);
        Ok(vec![Expression {
            depth: kind.depth(),
            kind,
            span: start.through(self.previous()),
        }])
    }

    fn arguments(&mut self, close: &str) -> Result<Vec<Expression>, Diagnostic> {
        self.lines();
        let mut values = Vec::new();
        while !self.is(close) {
            values.push(self.expression(0)?);
            self.separator(close)?;
        }
        self.expect(close)?;
        Ok(values)
    }
}
