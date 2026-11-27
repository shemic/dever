//! rule 的条件与结果分开解析；只由真实分隔符结束单元格。

use super::Parser;
use crate::syntax::{ast::*, diagnostic::Diagnostic, lex::token::Kind};

impl Parser {
    pub(super) fn rule(&mut self, inputs: usize, outputs: usize) -> Result<Rule, Diagnostic> {
        self.expect("|")?;
        let mut header = Vec::new();
        loop {
            header.push(self.name()?);
            self.expect("|")?;
            if matches!(self.current().kind, Kind::Newline | Kind::End) {
                break;
            }
        }
        let result_count = outputs.max(1);
        // name 也可以是业务参数；只有额外的一列才是行名。
        let named = header[0].0 == "name" && header.len() == inputs + result_count + 1;
        if header.len() != inputs + result_count + usize::from(named) {
            return Err(self.error("rule columns must match the input and output signature"));
        }
        self.lines();
        let mut rows = Vec::new();
        while self.is("|") {
            let start = self.expect("|")?;
            let name = if named {
                let name = self.name()?;
                self.expect("|")?;
                Some(name)
            } else {
                None
            };
            let mut conditions = Vec::new();
            for _ in 0..inputs {
                let start = self.current().span;
                let mut alternatives = vec![self.pattern()?];
                while self.eat(",") {
                    alternatives.push(self.pattern()?);
                }
                conditions.push(Condition {
                    alternatives,
                    span: start.through(self.previous()),
                });
                self.expect("|")?;
            }
            let mut results = Vec::new();
            for _ in 0..result_count {
                let discarded = self.is("-")
                    && matches!(
                        self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                        Some(Kind::Symbol("|"))
                    );
                results.push(if discarded {
                    self.take();
                    None
                } else {
                    Some(self.expression(0)?)
                });
                self.expect("|")?;
            }
            rows.push(RuleRow {
                name,
                conditions,
                results,
                span: start.through(self.previous()),
            });
            self.line_end()?;
            self.lines();
        }
        if rows.is_empty() {
            return Err(self.error("rule requires at least one row"));
        }
        Ok(Rule {
            selectors: Vec::new(),
            header,
            rows,
        })
    }

    pub(super) fn block_rule(
        &mut self,
        inputs: &[Field],
        outputs: &[Field],
    ) -> Result<Rule, Diagnostic> {
        let selectors = self
            .rule_selectors()?
            .into_iter()
            .map(|(name, span)| {
                inputs.iter().position(|f| f.name == name).ok_or_else(|| {
                    Diagnostic::new("P001", "rule selector must name an input", span)
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let rows = self.rule_branches(inputs.len(), &selectors, outputs.len())?;
        self.line_end()?;
        let mut header = inputs
            .iter()
            .chain(outputs)
            .map(|f| (f.name.clone(), f.span))
            .collect::<Vec<_>>();
        if outputs.is_empty() {
            header.push(("do".into(), self.previous()));
        }
        Ok(Rule {
            selectors,
            header,
            rows,
        })
    }

    pub(super) fn inline_rule(&mut self) -> Result<Rule, Diagnostic> {
        let header = self.rule_selectors()?;
        let selectors = (0..header.len()).collect::<Vec<_>>();
        let rows = self.rule_branches(header.len(), &selectors, 1)?;
        Ok(Rule {
            selectors,
            header,
            rows,
        })
    }

    fn rule_selectors(&mut self) -> Result<Vec<(String, crate::syntax::source::Span)>, Diagnostic> {
        let tuple = self.eat("(");
        let mut selectors = Vec::new();
        loop {
            let (name, span) = self.name()?;
            if selectors.iter().any(|(other, _)| other == &name) {
                return Err(Diagnostic::new("P001", "duplicate rule selector", span));
            }
            selectors.push((name, span));
            if !tuple || !self.eat(",") {
                break;
            }
        }
        if tuple {
            self.expect(")")?;
        }
        Ok(selectors)
    }

    fn rule_branches(
        &mut self,
        width: usize,
        selectors: &[usize],
        outputs: usize,
    ) -> Result<Vec<RuleRow>, Diagnostic> {
        self.expect("{")?;
        self.lines();
        let mut rows = Vec::new();
        while !self.is("}") {
            let start = self.current().span;
            let mut conditions = vec![
                Condition {
                    alternatives: vec![Pattern::Any],
                    span: start
                };
                width
            ];
            if selectors.len() > 1 {
                self.expect("(")?;
            }
            for (position, &index) in selectors.iter().enumerate() {
                if position > 0 {
                    self.expect(",")?;
                }
                let span = self.current().span;
                let mut alternatives = vec![self.pattern()?];
                while selectors.len() == 1 && self.eat(",") {
                    alternatives.push(self.pattern()?);
                }
                conditions[index] = Condition {
                    alternatives,
                    span: span.through(self.previous()),
                };
            }
            if selectors.len() > 1 {
                self.expect(")")?;
            }
            self.expect("=>")?;
            let mut results = vec![Some(self.expression(0)?)];
            for _ in 1..outputs {
                self.expect(",")?;
                results.push(Some(self.expression(0)?));
            }
            rows.push(RuleRow {
                name: None,
                conditions,
                results,
                span: start.through(self.previous()),
            });
            if !self.is("}") {
                self.line_end()?;
                self.lines();
            }
        }
        if rows.is_empty() {
            return Err(self.error("rule requires at least one branch"));
        }
        self.expect("}")?;
        Ok(rows)
    }

    pub(super) fn pattern(&mut self) -> Result<Pattern, Diagnostic> {
        if self.is("-") {
            if matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Number(_))
            ) {
                return Ok(Pattern::Literal(Literal::Number(self.number()?)));
            }
            self.take();
            return Ok(Pattern::Any);
        }
        if self.eat("other") {
            return Ok(Pattern::Other);
        }
        let bounds = self.bounds()?;
        if !bounds.is_empty() {
            return Ok(Pattern::Range(bounds));
        }
        let token = self.take();
        match token.kind {
            Kind::Number(value) => Ok(Pattern::Literal(Literal::Number(value))),
            Kind::Text(value) => Ok(Pattern::Literal(Literal::Text(value))),
            Kind::Name(value) if value == "true" || value == "false" => {
                Ok(Pattern::Literal(Literal::Bool(value == "true")))
            }
            Kind::Name(value) if value == "null" => Ok(Pattern::Literal(Literal::Null)),
            Kind::Name(mut name) => {
                while self.eat(".") {
                    name.push('.');
                    name.push_str(&self.name()?.0);
                }
                let mut bindings = Vec::new();
                if self.eat("(") {
                    self.lines();
                    while !self.is(")") {
                        bindings.push(self.name()?.0);
                        self.separator(")")?;
                    }
                    self.expect(")")?;
                }
                Ok(Pattern::Variant(name, bindings))
            }
            _ => Err(Diagnostic::new(
                "P001",
                "expected a rule condition",
                token.span,
            )),
        }
    }
}
