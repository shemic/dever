//! 在调用图的依赖顺序中检查真实效果；普通计算与表格参数不能隐藏外部动作。
use crate::compiler::{
    model::*,
    project::{Module, Role},
};
use crate::syntax::diagnostic::Diagnostic;

pub(super) fn check(
    body: &Body,
    module: &Module,
    functions: &[Option<Function>],
    transaction: bool,
) -> Result<Effects, Diagnostic> {
    let mut checker = Check {
        transaction,
        functions,
        effects: Effects::default(),
        blocking_site: None,
    };
    let allowed = matches!(module.role, Role::App | Role::Adapter | Role::Test);
    match body {
        Body::Contract => {}
        Body::Dispatch(dispatch) => {
            for variant in &dispatch.variants {
                checker.expression(&variant.call, true)?;
            }
        }
        Body::Statements {
            statements, flow, ..
        } => {
            if let Some(rows) = flow {
                for (statement, row) in statements.iter().zip(rows) {
                    if row.parallel.is_some() && statement.value().effects(functions).database {
                        if transaction {
                            return Err(Diagnostic::new(
                                "C013",
                                "transaction cannot access its connection concurrently",
                                row.span,
                            ));
                        }
                        checker.effects.concurrent_database = true;
                    }
                }
            }
            for statement in statements {
                match statement {
                    Statement::Assign { value, .. } | Statement::Action(value) => {
                        checker.expression(value, allowed && flow.is_some())?;
                    }
                    Statement::Check { condition, error } => {
                        checker.expression(condition, false)?;
                        checker.expression(error, false)?;
                    }
                    Statement::NonNull { value, error, .. } => {
                        checker.expression(value, false)?;
                        checker.expression(error, false)?;
                    }
                }
            }
        }
        Body::Rule(rows) => {
            for value in rows.iter().flat_map(|row| &row.results) {
                checker.expression(value, allowed)?;
            }
        }
        Body::Loop(iteration) => checker.iteration(iteration, allowed)?,
    }
    if matches!(body,Body::Loop(iteration) if iteration.parallel.is_some())
        && checker.effects.database
    {
        checker.effects.concurrent_database = true;
    }
    if checker.effects.blocking && checker.effects.suspends {
        return Err(Diagnostic::new(
            "C013",
            "suspending code must place synchronous blocking calls inside blocking(...)",
            checker.blocking_site.expect("blocking effect has a source"),
        ));
    }
    Ok(checker.effects)
}

pub(super) fn pure(value: &Expression, functions: &[Option<Function>]) -> Result<(), Diagnostic> {
    Check {
        transaction: false,
        functions,
        effects: Effects::default(),
        blocking_site: None,
    }
    .expression(value, false)
}

struct Check<'a> {
    transaction: bool,
    functions: &'a [Option<Function>],
    effects: Effects,
    blocking_site: Option<crate::syntax::source::Span>,
}

impl Check<'_> {
    fn iteration(&mut self, iteration: &Loop, allowed: bool) -> Result<(), Diagnostic> {
        if let Some(limit) = &iteration.parallel {
            self.expression(limit, false)?;
            if !allowed {
                return Err(Diagnostic::new(
                    "C013",
                    "parallel loop belongs in app/adapter",
                    limit.span,
                ));
            }
            self.effects.suspends = true;
        }
        match &iteration.source {
            LoopSource::Stream(value) | LoopSource::SyncStream(value) => {
                if self.transaction {
                    return Err(Diagnostic::new(
                        "C013",
                        "transaction flow cannot consume a stream",
                        value.span,
                    ));
                }
                self.expression(value, allowed)?;
                if !allowed {
                    return Err(Diagnostic::new(
                        "C013",
                        "stream consumption belongs in app/adapter",
                        value.span,
                    ));
                }
                self.effects.stream = true;
                if matches!(iteration.source, LoopSource::Stream(_)) {
                    self.effects.suspends = true;
                } else {
                    self.effects.file = true;
                    self.effects.blocking = true;
                    self.blocking_site.get_or_insert(value.span);
                }
            }
            LoopSource::List(value) | LoopSource::Bytes(value) => {
                self.expression(value, allowed)?
            }
            LoopSource::Range(start, end) => {
                self.expression(start, false)?;
                self.expression(end, false)?;
            }
            LoopSource::Walk { seed, update, .. } => {
                self.expression(seed, false)?;
                self.expression(update, allowed)?;
            }
        }
        for row in &iteration.rows {
            if let Some(fold) = &row.fold {
                self.expression(&fold.seed, false)?;
            }
            if let Some(value) = &row.value {
                self.expression(value, allowed)?;
            }
        }
        Ok(())
    }
    fn expression(&mut self, value: &Expression, allowed: bool) -> Result<(), Diagnostic> {
        let effects = value.effects(self.functions);
        if self.transaction {
            // 读时钟可用于同一事务的时间字段；等待、随机和其他外部效果不能藏在子调用中。
            if !effects.transaction_safe() {
                let mut error = Diagnostic::new(
                    "C013",
                    "transaction flow cannot perform external I/O, wait, spawn tasks or compute passwords",
                    value.span,
                );
                if let ExpressionKind::Call(target, _) = value.kind {
                    error.related.push((
                        self.functions[target].as_ref().unwrap().signature.span,
                        "effectful target in transaction".into(),
                    ));
                }
                return Err(error);
            }
        }
        if effects.blocking {
            self.blocking_site.get_or_insert(value.span);
        }
        if !allowed && !effects.pure() {
            let mut error = Diagnostic::new(
                "C013",
                "effectful calls require an explicit app/adapter table step or result cell; ordinary functions, arguments, checks, filters and sort keys must be pure",
                value.span,
            );
            if let ExpressionKind::Call(target, _) = value.kind {
                error.related.push((
                    self.functions[target].as_ref().unwrap().signature.span,
                    "effectful target; its effects include callees and bound handlers".into(),
                ));
            }
            return Err(error);
        }
        self.effects.include(effects);
        use ExpressionKind::*;
        match &value.kind {
            // 捕获只改变失败出口；可空/数值提升是编译器转换，不是隐藏调用。
            Rule { rows, .. } => {
                for r in rows {
                    self.expression(&r.results[0], allowed)?;
                }
            }
            Loop(l) => self.iteration(l, allowed)?,
            Capture(capture) => self.expression(&capture.call, allowed)?,
            Some(inner) | DecimalFromInt(inner) => self.expression(inner, allowed)?,
            Builtin(crate::compiler::model::Builtin::Task(op), arguments) => {
                for (index, argument) in arguments.iter().enumerate() {
                    let nested = matches!(op, TaskOp::Race(_))
                        || (index == 0
                            && matches!(
                                op,
                                TaskOp::Wait(_) | TaskOp::Stop(_) | TaskOp::Timeout { .. }
                            ));
                    self.expression(argument, allowed && nested)?;
                }
            }
            Builtin(crate::compiler::model::Builtin::Test(TestOp::AssertRow(_)), arguments) => {
                self.expression(&arguments[0], allowed)?;
            }
            Call(_, arguments)
            | Builtin(_, arguments)
            | Variant(_, _, arguments)
            | List(arguments) => {
                for argument in arguments {
                    self.expression(argument, false)?;
                }
            }
            Field(inner, _) | Unary(_, inner) | Fail(inner) => self.expression(inner, false)?,
            Binary(_, left, right) | UpdateField(left, _, right) => {
                self.expression(left, false)?;
                self.expression(right, false)?;
            }
            Record(_, fields) => {
                for (_, value) in fields {
                    self.expression(value, false)?;
                }
            }
            Map { entries, .. } => {
                for (key, value) in entries {
                    self.expression(key, false)?;
                    self.expression(value, false)?;
                }
            }
            Number(_)
            | Text(_)
            | QuerySql { .. }
            | JsonLiteral { .. }
            | Bool(_)
            | Null
            | ApiError(_)
            | Variable(_)
            | Setting(_) => {}
        }
        Ok(())
    }
}

/// long 入口中写库必须属于显式事务；沿已绑定调用图检查，handler 也不能绕过。
pub(super) fn long_entry(
    root: usize,
    functions: &[Option<Function>],
    span: crate::syntax::source::Span,
) -> Result<(), Diagnostic> {
    let mut pending = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(index) = pending.pop() {
        if !seen.insert(index) {
            continue;
        }
        let function = functions[index].as_ref().unwrap();
        if function.transaction {
            continue;
        }
        let expressions = match &function.body {
            Body::Statements { statements, .. } => {
                statements.iter().map(Statement::value).collect::<Vec<_>>()
            }
            Body::Rule(rows) => rows.iter().flat_map(|row| &row.results).collect(),
            Body::Loop(iteration) => iteration.expressions().collect(),
            Body::Contract => Vec::new(),
            Body::Dispatch(dispatch) => dispatch.variants.iter().map(|v| &v.call).collect(),
        };
        let mut invalid = None;
        for expression in expressions {
            expression.visit(&mut |value| {
                match &value.kind {
                    ExpressionKind::Call(target, _) => pending.push(*target),
                    ExpressionKind::Builtin(Builtin::Task(op), arguments) => {
                        pending.extend(op.targets(arguments))
                    }
                    ExpressionKind::Builtin(
                        Builtin::Standard(StandardOp::HttpServe { target, .. }),
                        _,
                    ) => pending.push(*target),
                    ExpressionKind::Builtin(
                        Builtin::Database {
                            operation:
                                DatabaseOp::Sql { write: true, .. }
                                | DatabaseOp::NotifyChange
                                | DatabaseOp::Create
                                | DatabaseOp::CreateMany
                                | DatabaseOp::Upsert(_)
                                | DatabaseOp::Update(_)
                                | DatabaseOp::UpdateOne
                                | DatabaseOp::Delete(_),
                            ..
                        },
                        _,
                    ) => invalid = Some(value.span),
                    ExpressionKind::Builtin(
                        Builtin::Standard(StandardOp::StageBytes) | Builtin::Enqueue { .. },
                        _,
                    ) => invalid = Some(value.span),
                    _ => {}
                }
                true
            });
        }
        if let Some(site) = invalid {
            let mut error =
                Diagnostic::new("C013", "long entry writes require a transaction flow", site);
            error.related.push((span, "long entry".into()));
            return Err(error);
        }
    }
    Ok(())
}
