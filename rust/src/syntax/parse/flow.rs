//! 流程格复用普通表达式和守卫，不把 kind 文本当成可执行操作。

use super::Parser;
use crate::syntax::{ast::*, diagnostic::Diagnostic};

impl Parser {
    pub(super) fn flow(&mut self) -> Result<Vec<FlowStep>, Diagnostic> {
        for token in ["|", "step", "|", "kind", "|"] {
            self.expect(token)?;
        }
        let parallel = self.eat("parallel");
        if parallel {
            self.expect("|")?;
        }
        self.expect("do")?;
        self.expect("|")?;
        self.line_end()?;
        self.lines();
        let mut steps = Vec::new();
        while self.is("|") {
            let start = self.expect("|")?;
            let binding = if self.eat("-") {
                None
            } else {
                let (name, span) = self.name()?;
                let kind = if self.eat(":") {
                    Some(self.type_ref()?)
                } else {
                    None
                };
                Some((name, span, kind))
            };
            self.expect("|")?;
            let kind_span = self.current().span;
            let kind = if self.eat("-") {
                None
            } else {
                let (name, span) = self.name()?;
                Some(match name.as_str() {
                    "calc" => StepKind::Calc,
                    "rule" => StepKind::Rule,
                    "loop" => StepKind::Loop,
                    "flow" => StepKind::Flow,
                    "data" => StepKind::Model,
                    "port" => StepKind::Port,
                    "check" => StepKind::Check,
                    _ => return Err(Diagnostic::new("P001", "unknown flow step kind", span)),
                })
            };
            self.expect("|")?;
            let group = if parallel {
                let name = if self.eat("-") {
                    None
                } else {
                    Some(self.name()?.0)
                };
                self.expect("|")?;
                name
            } else {
                None
            };
            let value = self.expression(0)?;
            let statement = if self.eat("else") {
                if binding.is_some() {
                    return Err(self.error("a check step must use '-' as its binding"));
                }
                let error = self.expression(0)?;
                Statement::Check {
                    condition: value,
                    error,
                    span: start.through(self.previous()),
                }
            } else if let Some((name, span, kind)) = binding {
                Statement::Assign {
                    target: Expression {
                        kind: ExpressionKind::Name(name),
                        span,
                        depth: 1,
                    },
                    kind,
                    value,
                    span: start.through(self.previous()),
                }
            } else {
                Statement::Action(value)
            };
            self.expect("|")?;
            steps.push(FlowStep {
                parallel: group,
                statement,
                kind,
                kind_span,
                span: start.through(self.previous()),
            });
            self.line_end()?;
            self.lines();
        }
        if steps.is_empty() {
            return Err(self.error("flow requires at least one step"));
        }
        Ok(steps)
    }
}
