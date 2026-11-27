//! 循环来源和聚合保持明确节点；不会转为函数回调字符串或运行时表。

use super::Parser;
use crate::syntax::{ast::*, diagnostic::Diagnostic, lex::token::Kind};

impl Parser {
    pub(super) fn iteration(&mut self) -> Result<Loop, Diagnostic> {
        self.expect("|")?;
        self.expect("each")?;
        let (item, item_span) = self.name()?;
        self.expect("in")?;
        let source = self.expression(0)?;
        let parallel = if self.eat("parallel") {
            Some(Box::new(self.expression(0)?))
        } else {
            None
        };
        self.expect("|")?;
        let mut filters = Vec::new();
        while !self.is("result") && !self.is("take") && !self.is("sort") {
            filters.push(self.expression(0)?);
            self.expect("|")?;
        }
        let sort = self.eat("sort");
        if sort {
            self.expect("|")?;
        }
        let take = self.eat("take");
        if take {
            self.expect("|")?;
        }
        self.expect("result")?;
        self.expect("|")?;
        self.line_end()?;
        self.lines();
        let mut rows = Vec::new();
        while self.is("|") {
            let start = self.expect("|")?;
            let output = if self.eat("-") {
                None
            } else {
                Some(self.name()?.0)
            };
            self.expect("|")?;
            let mut conditions = Vec::new();
            for _ in &filters {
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
            let keys = if sort { self.loop_column()? } else { None };
            let limit = if take { self.loop_column()? } else { None };
            let (aggregate, value, fold) = self.aggregate()?;
            self.expect("|")?;
            rows.push(LoopRow {
                guard: None,
                output,
                conditions,
                take: limit,
                sort: keys,
                aggregate,
                value,
                fold,
                span: start.through(self.previous()),
            });
            self.line_end()?;
            self.lines();
        }
        if rows.is_empty() {
            return Err(self.error("loop requires at least one row"));
        }
        Ok(Loop {
            item,
            item_span,
            source,
            parallel,
            filters,
            take,
            sort,
            rows,
        })
    }
    fn aggregate(&mut self) -> Result<(Aggregate, Option<Expression>, Option<Fold>), Diagnostic> {
        let (operation, span) = self.name()?;
        let aggregate = match operation.as_str() {
            "list" => Aggregate::List,
            "group" => Aggregate::Group,
            "index" => Aggregate::Index,
            "fold" => Aggregate::Fold,
            "foldUntil" => Aggregate::FoldUntil,
            "sum" => Aggregate::Sum,
            "count" => Aggregate::Count,
            "first" => Aggregate::First,
            "min" => Aggregate::Min,
            "max" => Aggregate::Max,
            "any" => Aggregate::Any,
            "all" => Aggregate::All,
            "do" => Aggregate::Do,
            _ => return Err(Diagnostic::new("P001", "unknown loop aggregate", span)),
        };
        let fold = if matches!(aggregate, Aggregate::Fold | Aggregate::FoldUntil) {
            self.expect("(")?;
            let (accumulator, span) = self.name()?;
            self.expect("=")?;
            let seed = self.expression(0)?;
            self.expect(",")?;
            Some(Fold {
                accumulator,
                span,
                seed,
            })
        } else {
            None
        };
        let value = if aggregate == Aggregate::Count {
            None
        } else {
            Some(self.expression(0)?)
        };
        if fold.is_some() {
            self.expect(")")?;
        }
        Ok((aggregate, value, fold))
    }
    pub(super) fn block_loop(&mut self, outputs: &[&str]) -> Result<Loop, Diagnostic> {
        let (item, item_span) = self.name()?;
        self.expect("in")?;
        let source = self.block_selector()?;
        self.expect("{")?;
        self.lines();
        let mut rows = Vec::new();
        while !self.is("}") {
            let start = self.current().span;
            let output = if matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Symbol("="))
            ) {
                let name = self.name()?.0;
                self.expect("=")?;
                Some(name)
            } else if outputs.len() <= 1 {
                outputs.first().map(|f| f.to_string())
            } else {
                return Err(self.error("name each output of a multi-output loop"));
            };
            let (guard, (aggregate, value, fold)) = if self.eat("rule") {
                let selector = self.block_selector()?;
                self.expect("{")?;
                self.lines();
                let mut selected = None;
                let mut skipped = None;
                while !self.is("}") {
                    let branch = if self.eat("true") {
                        true
                    } else {
                        self.expect("false")?;
                        false
                    };
                    self.expect("=>")?;
                    if self.eat("skip") {
                        if skipped.replace(branch).is_some() {
                            return Err(self.error("duplicate skip branch"));
                        }
                    } else if selected.is_none() {
                        selected = Some((branch, self.aggregate()?));
                    } else {
                        return Err(self.error("expected one aggregate and one skip branch"));
                    }
                    self.separator("}")?;
                }
                self.expect("}")?;
                let Some((branch, aggregate)) = selected else {
                    return Err(self.error("missing aggregate branch"));
                };
                if skipped != Some(!branch) {
                    return Err(self.error("skip must cover the opposite Bool branch"));
                }
                (Some((selector, branch)), aggregate)
            } else {
                (None, self.aggregate()?)
            };
            rows.push(LoopRow {
                guard,
                output,
                aggregate,
                value,
                fold,
                span: start.through(self.previous()),
                conditions: vec![],
                take: None,
                sort: None,
            });
            if !self.is("}") {
                self.line_end()?;
                self.lines();
            }
        }
        if rows.is_empty() {
            return Err(self.error("loop requires an aggregate"));
        }
        self.expect("}")?;
        Ok(Loop {
            item,
            item_span,
            source,
            parallel: None,
            filters: vec![],
            sort: false,
            take: false,
            rows,
        })
    }
    fn block_selector(&mut self) -> Result<Expression, Diagnostic> {
        let old = self.block_depth.replace(self.depth + 1);
        let value = self.expression(0);
        self.block_depth = old;
        value
    }
    fn loop_column(&mut self) -> Result<Option<Expression>, Diagnostic> {
        let absent = self.is("-")
            && matches!(
                self.tokens.get(self.cursor + 1).map(|t| &t.kind),
                Some(Kind::Symbol("|"))
            );
        let value = if absent {
            self.take();
            None
        } else {
            Some(self.expression(0)?)
        };
        self.expect("|")?;
        Ok(value)
    }
}
