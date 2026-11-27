//! 普通函数、check 和 CMD 绑定共享签名；旧分句及 pure 修饰不再接受。

use super::Parser;
use crate::syntax::{ast::*, diagnostic::Diagnostic, lex::token::Kind};

impl Parser {
    pub(super) fn declaration(&mut self) -> Result<Declaration, Diagnostic> {
        if self.is("external") {
            return self.external();
        }
        if self.eat("relation") {
            let start = self.previous();
            let name = self.name()?.0;
            self.expect("=")?;
            let target = self.path()?.0;
            self.line_end()?;
            return Ok(Declaration::Relation {
                name,
                target,
                span: start.through(self.previous()),
            });
        }
        if self.eat("rest") {
            let start = self.previous();
            let model = self.path()?.0;
            self.line_end()?;
            return Ok(Declaration::Rest {
                model,
                span: start.through(self.previous()),
            });
        }
        if self.eat("sql") {
            let start = self.previous();
            let name = self.name()?.0;
            let inputs = self.fields()?;
            let outputs = self.fields()?;
            let value = self.expression(0)?;
            self.line_end()?;
            return Ok(Declaration::Sql {
                name,
                inputs,
                outputs,
                value,
                span: start.through(self.previous()),
            });
        }
        if self.is("migrate")
            && matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Name(_))
            )
        {
            let start = self.take().span;
            let name = self.name()?.0;
            self.expect("{")?;
            self.lines();
            let mut steps = Vec::new();
            while !self.is("}") {
                if self.eat("drop") {
                    steps.push(MigrationStep::Drop(self.name()?.0));
                } else {
                    let before = if self.eat("before") {
                        true
                    } else {
                        self.expect("after")?;
                        false
                    };
                    steps.push(MigrationStep::Data {
                        before,
                        value: self.expression(0)?,
                    });
                }
                self.separator("}")?;
            }
            self.expect("}")?;
            self.line_end()?;
            return Ok(Declaration::Migration {
                name,
                steps,
                span: start.through(self.previous()),
            });
        }
        if self.is("seed")
            && matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Symbol("{"))
            )
        {
            let start = self.take().span;
            self.expect("{")?;
            self.lines();
            let mut rows = Vec::new();
            while !self.is("}") {
                rows.push(self.expression(0)?);
                self.separator("}")?;
            }
            self.expect("}")?;
            self.line_end()?;
            return Ok(Declaration::Seed {
                rows,
                span: start.through(self.previous()),
            });
        }
        // 按括号内字段列表识别索引，index(value: Int) 仍是普通函数。
        if (self.is("index") || self.is("unique"))
            && matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Symbol("("))
            )
            && matches!(
                self.tokens.get(self.cursor + 3).map(|t| &t.kind),
                Some(Kind::Symbol("," | ")"))
            )
        {
            let start = self.current().span;
            let unique = self.name()?.0 == "unique";
            self.expect("(")?;
            let mut fields = vec![self.name()?.0];
            while self.eat(",") {
                fields.push(self.name()?.0);
            }
            self.expect(")")?;
            self.line_end()?;
            return Ok(Declaration::Index {
                unique,
                fields,
                span: start.through(self.previous()),
            });
        }
        if self.eat("const") {
            let start = self.previous();
            let name = self.name()?.0;
            let kind = if self.eat(":") {
                Some(self.type_ref()?)
            } else {
                None
            };
            self.expect("=")?;
            let value = self.expression(0)?;
            self.line_end()?;
            return Ok(Declaration::Constant(Constant {
                name,
                kind,
                value,
                span: start.through(self.previous()),
            }));
        }
        if self.eat("setting") {
            let start = self.previous();
            if self.eat("{") {
                self.lines();
                let mut fields = Vec::new();
                while !self.is("}") {
                    fields.push(self.field(false)?);
                    self.separator("}")?;
                }
                self.expect("}")?;
                self.line_end()?;
                return Ok(Declaration::AdapterSetting(TypeDeclaration {
                    display_name: None,
                    global: false,
                    name: "Setting".into(),
                    body: TypeBody::Record(fields),
                    span: start.through(self.previous()),
                }));
            }
            let name = self.name()?.0;
            self.expect(":")?;
            let kind = self.type_ref()?;
            self.line_end()?;
            return Ok(Declaration::Setting(Field {
                modifiers: Vec::new(),
                name,
                kind,
                private: false,
                span: start.through(self.previous()),
            }));
        }
        if self.eat("database") {
            let start = self.previous();
            let name = self.name()?.0;
            self.line_end()?;
            return Ok(Declaration::Database {
                name,
                span: start.through(self.previous()),
            });
        }
        let global = self.eat("global");
        if global && !self.is("type") {
            return Err(self.error("global requires a Model type"));
        }
        if self.is("type") {
            let mut declaration = self.type_declaration()?;
            declaration.global = global;
            self.line_end()?;
            return Ok(Declaration::Type(declaration));
        }
        if self.is("schedule") {
            return self.schedule();
        }
        self.entry_or_function()
    }

    fn entry_or_function(&mut self) -> Result<Declaration, Diagnostic> {
        let entry_start = self.current().span;
        let access = if self.eat("public") {
            Access::Public
        } else if self.eat("authenticated") {
            Access::Authenticated
        } else {
            Access::Protected
        };
        let long = self.eat("long");
        if matches!(&self.current().kind, Kind::Name(name) if matches!(name.as_str(), "get" | "post" | "put" | "delete"))
            && matches!(
                self.tokens.get(self.cursor + 1).map(|token| &token.kind),
                Some(Kind::Name(_))
            )
        {
            let method = self.name()?.0;
            let name = self.name()?.0;
            self.expect("=")?;
            let target = self.path()?.0;
            self.line_end()?;
            return Ok(Declaration::Http(HttpEntry {
                access,
                long,
                method,
                name,
                target,
                span: entry_start.through(self.previous()),
            }));
        }
        if access != Access::Protected {
            return Err(self.error("access must modify an HTTP entry"));
        }
        if long && !self.is("cmd") && !self.is("job") {
            return Err(self.error("long must modify an entry"));
        }
        if self.is("job") {
            return self.job(long);
        }
        if self.eat("cmd") {
            let start = self.previous();
            let name = self.name()?.0;
            self.expect("=")?;
            let target = self.path()?.0;
            self.line_end()?;
            return Ok(Declaration::Command {
                long,
                name,
                target,
                span: start.through(self.previous()),
            });
        }
        let start = self.current().span;
        let transaction = self.eat("transaction");
        if transaction && !self.is("flow") {
            return Err(self.error("transaction must modify a flow"));
        }
        let rule = self.eat("rule");
        let flow = !rule && self.eat("flow");
        let iteration = !rule && !flow && self.eat("loop");
        let name = self.path()?.0;
        let inputs = self.fields()?;
        if rule || flow || iteration {
            self.lines();
        }
        let outputs = self.fields()?;
        let fails = if self.eat("fails") {
            Some(self.type_ref()?)
        } else {
            None
        };
        let recover = if self.eat("recover") {
            self.expect("(")?;
            let token = self.take();
            let Kind::Text(reason) = token.kind else {
                return Err(Diagnostic::new(
                    "P001",
                    "expected recovery reason",
                    token.span,
                ));
            };
            self.expect(")")?;
            Some(reason)
        } else {
            None
        };
        if rule || flow || iteration {
            self.lines();
        }
        let block = (rule || flow || iteration) && !self.is("|");
        let body = if !rule
            && !flow
            && !iteration
            && (fails.is_some() || matches!(self.current().kind, Kind::Newline | Kind::End))
        {
            self.line_end()?;
            Body::Contract
        } else if rule {
            Body::Rule(if block {
                self.block_rule(&inputs, &outputs)?
            } else {
                self.rule(inputs.len(), outputs.len())?
            })
        } else if iteration {
            Body::Loop(if block {
                let l =
                    self.block_loop(&outputs.iter().map(|f| f.name.as_str()).collect::<Vec<_>>())?;
                self.line_end()?;
                l
            } else {
                self.iteration()?
            })
        } else if flow {
            Body::Flow(if block {
                let statements = self.statements()?;
                self.line_end()?;
                statements
                    .into_iter()
                    .map(|statement| {
                        let span = match &statement {
                            Statement::Assign { span, .. } | Statement::Check { span, .. } => *span,
                            Statement::Action(value) => value.span,
                        };
                        FlowStep {
                            statement,
                            parallel: None,
                            kind: None,
                            span,
                            kind_span: span,
                        }
                    })
                    .collect()
            } else {
                self.flow()?
            })
        } else {
            let body = self.statements()?;
            self.line_end()?;
            Body::Statements(body)
        };
        Ok(Declaration::Function(Function {
            block,
            transaction,
            name,
            inputs,
            outputs,
            recover,
            fails,
            body,
            span: start.through(self.previous()),
        }))
    }

    fn statements(&mut self) -> Result<Vec<Statement>, Diagnostic> {
        self.expect("{")?;
        self.lines();
        let mut statements = Vec::new();
        while !self.is("}") {
            let start = self.current().span;
            let statement = if self.eat("check") {
                let condition = self.expression(0)?;
                self.expect("else")?;
                let error = self.expression(0)?;
                Statement::Check {
                    condition,
                    error,
                    span: start.through(self.previous()),
                }
            } else {
                let target = self.expression(0)?;
                let kind = if self.eat(":") {
                    Some(self.type_ref()?)
                } else {
                    None
                };
                if kind.is_some() || self.is("=") {
                    self.expect("=")?;
                    let value = self.expression(0)?;
                    Statement::Assign {
                        target,
                        kind,
                        value,
                        span: start.through(self.previous()),
                    }
                } else {
                    Statement::Action(target)
                }
            };
            statements.push(statement);
            if !self.is("}") {
                self.line_end()?;
            }
            self.lines();
        }
        self.expect("}")?;
        Ok(statements)
    }
}
