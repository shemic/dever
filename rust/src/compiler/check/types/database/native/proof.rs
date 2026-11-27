//! 使用库 AST 核对依赖和只读性，不能把函数调用或锁定查询视作纯读取。
use super::*;
use sqlparser::ast::{
    Expr, ObjectName, Query, Select, SetExpr, Statement, TableFactor, Visit, Visitor,
};
use std::ops::ControlFlow;

pub(super) fn query(
    statement: &Statement,
    owner: usize,
    definitions: &[Definition],
    dependencies: &mut Vec<usize>,
    span: Span,
) -> Result<bool, Diagnostic> {
    if !matches!(statement, Statement::Query(_)) {
        return Err(Diagnostic::new(
            "C014",
            "named SQL requires one SELECT/WITH query",
            span,
        ));
    }
    let mut proof = Proof {
        owner,
        definitions,
        dependencies,
        readonly: true,
    };
    if let ControlFlow::Break(message) = statement.visit(&mut proof) {
        return Err(Diagnostic::new("C014", message, span));
    }
    Ok(proof.readonly)
}
struct Proof<'a> {
    owner: usize,
    definitions: &'a [Definition],
    dependencies: &'a mut Vec<usize>,
    readonly: bool,
}
impl Visitor for Proof<'_> {
    type Break = &'static str;
    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        self.readonly &= query.with.is_none()
            && query.locks.is_empty()
            && query.for_clause.is_none()
            && query.settings.is_none()
            && query.format_clause.is_none()
            && query.pipe_operators.is_empty()
            && matches!(query.body.as_ref(), SetExpr::Select(_));
        ControlFlow::Continue(())
    }
    fn pre_visit_select(&mut self, select: &Select) -> ControlFlow<Self::Break> {
        self.readonly &= select.into.is_none()
            && select.lateral_views.is_empty()
            && select.connect_by.is_empty()
            && select.from.len() <= 1
            && select.from.iter().all(|table| table.joins.is_empty());
        ControlFlow::Continue(())
    }
    fn pre_visit_table_factor(&mut self, table: &TableFactor) -> ControlFlow<Self::Break> {
        self.readonly &= matches!(table, TableFactor::Table { args: None, .. });
        ControlFlow::Continue(())
    }
    fn pre_visit_relation(&mut self, name: &ObjectName) -> ControlFlow<Self::Break> {
        let name = match name.0.as_slice() {
            [part] => part.as_ident().map(|name| name.value.as_str()),
            _ => None,
        };
        if let Some((index, definition)) = self
            .definitions
            .iter()
            .enumerate()
            .find(|(_, d)| d.model.is_some() && name == Some(d.table().as_str()))
        {
            let owner = self.definitions[self.owner].model.as_ref().unwrap();
            let target = definition.model.as_ref().unwrap();
            if owner.database != target.database || owner.global != target.global {
                return ControlFlow::Break(
                    "SQL cannot mix database bindings or global and tenant Models",
                );
            }
            self.dependencies.push(index);
            self.readonly &= index == self.owner;
        } else {
            self.readonly = false;
        }
        ControlFlow::Continue(())
    }
    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        self.readonly &= matches!(
            expr,
            Expr::Identifier(_)
                | Expr::CompoundIdentifier(_)
                | Expr::Value(_)
                | Expr::BinaryOp { .. }
                | Expr::UnaryOp { .. }
                | Expr::Nested(_)
                | Expr::IsNull(_)
                | Expr::IsNotNull(_)
                | Expr::Between { .. }
        );
        ControlFlow::Continue(())
    }
}
