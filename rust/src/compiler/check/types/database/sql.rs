//! SQL 的词法、语法和遍历复用 sqlparser；这里只定义 Dever 迁移边界。
use crate::syntax::{diagnostic::Diagnostic, source::Span};
use sqlparser::{
    ast::{Ident, Statement, Value, ValueWithSpan, Visit, Visitor},
    dialect::{Dialect, PostgreSqlDialect, SQLiteDialect},
    parser::Parser,
};
use std::{collections::BTreeSet, ops::ControlFlow};

pub(super) fn parse(
    sql: &str,
    postgres: bool,
    count: usize,
    span: Span,
) -> Result<Statement, Diagnostic> {
    let invalid = |message| Diagnostic::new("C014", message, span);
    let dialect: &dyn Dialect = if postgres {
        &PostgreSqlDialect {}
    } else {
        &SQLiteDialect {}
    };
    let statements = Parser::parse_sql(dialect, sql)
        .map_err(|error| invalid(format!("invalid SQL: {error}")))?;
    if statements.len() != 1 {
        return Err(invalid("SQL requires exactly one statement".into()));
    }
    let mut boundary = Boundary {
        prefix: if postgres { '$' } else { '?' },
        count,
        bindings: BTreeSet::new(),
    };
    if let ControlFlow::Break(message) = statements.visit(&mut boundary) {
        return Err(invalid(message.into()));
    }
    if boundary.bindings.len() != count {
        return Err(invalid("SQL must use every supplied parameter".into()));
    }
    Ok(statements.into_iter().next().unwrap())
}

struct Boundary {
    prefix: char,
    count: usize,
    bindings: BTreeSet<usize>,
}

impl Visitor for Boundary {
    type Break = &'static str;
    fn pre_visit_value(&mut self, value: &ValueWithSpan) -> ControlFlow<Self::Break> {
        if let Value::Placeholder(name) = &value.value {
            let binding = name
                .strip_prefix(self.prefix)
                .and_then(|n| n.parse::<usize>().ok());
            match binding {
                Some(index) if (1..=self.count).contains(&index) => {
                    self.bindings.insert(index);
                }
                _ => {
                    return ControlFlow::Break(
                        "SQL requires complete numbered bindings for its dialect",
                    );
                }
            }
        }
        ControlFlow::Continue(())
    }
    fn pre_visit_ident(&mut self, ident: &Ident) -> ControlFlow<Self::Break> {
        let name = ident.value.to_ascii_lowercase();
        if name.starts_with("_dever_")
            || name.starts_with("sqlite_")
            || matches!(
                name.as_str(),
                "pg_catalog" | "pg_toast" | "information_schema"
            )
        {
            return ControlFlow::Break("SQL cannot access internal database objects");
        }
        ControlFlow::Continue(())
    }
}
