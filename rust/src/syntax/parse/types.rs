//! 签名和具体类型声明；约束保留精确字面量，尚不决定数值表示。

use super::{MAX_DEPTH, Parser};
use crate::syntax::{ast::*, diagnostic::Diagnostic, lex::token::Kind};

impl Parser {
    pub(super) fn type_ref(&mut self) -> Result<TypeRef, Diagnostic> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error("type nesting is too deep"));
        }
        let (name, start) = self.path()?;
        let handler = if name == "handler" {
            Some(Box::new(Handler {
                inputs: self.fields()?,
                outputs: self.fields()?,
            }))
        } else {
            None
        };
        if matches!(name.as_str(), "true" | "false" | "null" | "other") {
            return Err(Diagnostic::new(
                "P001",
                "expected a type, not a condition",
                start,
            ));
        }
        let mut arguments = Vec::new();
        if self.is("<")
            && matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Name(_))
            )
        {
            self.take();
            self.lines();
            loop {
                arguments.push(self.type_ref()?);
                self.lines();
                if !self.eat(",") {
                    break;
                }
                self.lines();
            }
            self.expect(">")?;
        }
        let mut parameters = Vec::new();
        if matches!(name.as_str(), "Text" | "Bytes" | "Decimal") && self.eat("(") {
            parameters.push(self.number()?);
            self.expect(",")?;
            parameters.push(self.number()?);
            self.expect(")")?;
        }
        let nullable = self.eat("?");
        let bounds = self.bounds()?;
        self.depth -= 1;
        Ok(TypeRef {
            parameters,
            name,
            handler,
            arguments,
            nullable,
            bounds,
            span: start.through(self.previous()),
        })
    }

    pub(super) fn bounds(&mut self) -> Result<Vec<Bound>, Diagnostic> {
        let mut bounds = Vec::new();
        while matches!(self.current().kind, Kind::Symbol("<" | "<=" | ">" | ">="))
            && matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Number(_) | Kind::Symbol("-"))
            )
        {
            let token = self.take();
            let Kind::Symbol(operator) = token.kind else {
                unreachable!()
            };
            let value = self.number()?;
            bounds.push(Bound {
                operator: operator.into(),
                value,
                span: token.span.through(self.previous()),
            });
            if !self.eat("and") {
                break;
            }
            if !matches!(self.current().kind, Kind::Symbol("<" | "<=" | ">" | ">=")) {
                return Err(self.error("expected a numeric bound after 'and'"));
            }
        }
        Ok(bounds)
    }

    pub(super) fn number(&mut self) -> Result<String, Diagnostic> {
        let negative = self.eat("-");
        let token = self.take();
        if let Kind::Number(value) = token.kind {
            Ok(if negative { format!("-{value}") } else { value })
        } else {
            Err(Diagnostic::new(
                "P001",
                "expected a numeric literal",
                token.span,
            ))
        }
    }

    pub(super) fn fields(&mut self) -> Result<Vec<Field>, Diagnostic> {
        self.expect("(")?;
        self.lines();
        let mut fields = Vec::new();
        while !self.is(")") {
            fields.push(self.field(false)?);
            self.separator(")")?;
        }
        self.expect(")")?;
        Ok(fields)
    }

    pub(super) fn field(&mut self, private: bool) -> Result<Field, Diagnostic> {
        let (name, start) = self.name()?;
        self.expect(":")?;
        let kind = self.type_ref()?;
        let mut modifiers = Vec::new();
        while [
            "default",
            "index",
            "unique",
            "raw",
            "lower",
            "upper",
            "generated",
            "name",
            "description",
            "external",
            "from",
            "create",
            "replace",
            "search",
        ]
        .iter()
        .any(|name| self.is(name))
        {
            let name = self.name()?.0;
            let value = if name == "from" {
                let (name, span) = self.name()?;
                Some(Expression {
                    kind: ExpressionKind::Name(name),
                    span,
                    depth: 0,
                })
            } else if matches!(name.as_str(), "create" | "replace" | "search") {
                self.expect("=")?;
                Some(self.expression(0)?)
            } else if matches!(name.as_str(), "name" | "description") {
                let span = self.current().span;
                Some(Expression {
                    kind: ExpressionKind::Literal(Literal::Text(self.display_text()?)),
                    span,
                    depth: 0,
                })
            } else if name == "default" {
                Some(self.expression(0)?)
            } else {
                None
            };
            modifiers.push((name, value));
        }
        Ok(Field {
            modifiers,
            name,
            kind,
            private,
            span: start.through(self.previous()),
        })
    }

    fn display_text(&mut self) -> Result<String, Diagnostic> {
        let token = self.take();
        match token.kind {
            Kind::Text(text) if !text.trim().is_empty() && !text.contains('\0') => Ok(text),
            _ => Err(Diagnostic::new(
                "P001",
                "expected nonempty quoted display text",
                token.span,
            )),
        }
    }

    pub(super) fn type_declaration(&mut self) -> Result<TypeDeclaration, Diagnostic> {
        let start = self.expect("type")?;
        let name = self.name()?.0;
        let display_name = if self.eat("name") {
            Some(self.display_text()?)
        } else {
            None
        };
        self.expect("{")?;
        self.lines();
        let record = self.is("private")
            || self.is("owner")
            || self.is("}")
            || matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Symbol(":"))
            );
        let body = if record {
            let mut fields = Vec::new();
            while !self.is("}") {
                let private = self.eat("private");
                let owner = self.eat("owner");
                let mut field = self.field(private)?;
                if owner {
                    self.expect("=")?;
                    field
                        .modifiers
                        .push(("owner".into(), Some(self.expression(0)?)));
                    field.span = field.span.through(self.previous());
                }
                fields.push(field);
                self.separator("}")?;
            }
            TypeBody::Record(fields)
        } else {
            let mut variants = Vec::new();
            while !self.is("}") {
                let start = self.current().span;
                let error = self.eat("error");
                let name = self.name()?.0;
                let fields = if self.is("(") {
                    self.fields()?
                } else {
                    Vec::new()
                };
                let label = if self.eat("=") {
                    let token = self.take();
                    let Kind::Text(label) = token.kind else {
                        return Err(Diagnostic::new(
                            "P001",
                            "expected a choice label",
                            token.span,
                        ));
                    };
                    Some(label)
                } else {
                    None
                };
                let display_name = if self.eat("name") {
                    Some(self.display_text()?)
                } else {
                    None
                };
                variants.push(Variant {
                    display_name,
                    name,
                    fields,
                    error,
                    label,
                    span: start.through(self.previous()),
                });
                self.separator("}")?;
            }
            TypeBody::Choice(variants)
        };
        self.expect("}")?;
        Ok(TypeDeclaration {
            display_name,
            global: false,
            name,
            body,
            span: start.through(self.previous()),
        })
    }
}
