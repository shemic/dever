use super::*;

pub(crate) fn check(body: &Body, locals: &[Field], span: Span) -> Result<(), Diagnostic> {
    let mut live = BTreeSet::new();
    let mut terminated = false;
    let mut value = |value: &Expression, flow: bool, binding: Option<usize>| {
        let operation = value.operation();
        if let ExpressionKind::Builtin(Builtin::Channel(_) | Builtin::Stream(_), arguments) =
            &operation.kind
        {
            if !flow {
                return Err(Diagnostic::new(
                    "C014",
                    "channel and stream operations require a flow calc step",
                    value.span,
                ));
            }
            for argument in arguments {
                plain(argument)?;
            }
            return Ok(());
        }
        if let ExpressionKind::Builtin(Builtin::Task(op), arguments) = &operation.kind {
            if !flow {
                return Err(Diagnostic::new(
                    "C014",
                    "task operations require a flow calc step",
                    value.span,
                ));
            }
            match op {
                TaskOp::Parallel(_) | TaskOp::Blocking(_) => {
                    for value in arguments {
                        plain(value)?;
                    }
                }
                TaskOp::Run(_) | TaskOp::Group => {
                    let local = binding.ok_or_else(|| {
                        Diagnostic::new("C014", "run/group must bind its resource", value.span)
                    })?;
                    live.insert(local);
                    for value in arguments {
                        plain(value)?;
                    }
                }
                TaskOp::GroupRun(_) => {
                    resource(&arguments[0], &mut live, false)?;
                    for value in &arguments[1..] {
                        plain(value)?;
                    }
                }
                TaskOp::Race(_) => {
                    for value in arguments {
                        resource(value, &mut live, true)?;
                    }
                }
                TaskOp::Wait(_)
                | TaskOp::Stop(_)
                | TaskOp::GroupWait
                | TaskOp::GroupStop
                | TaskOp::Timeout { .. } => {
                    resource(&arguments[0], &mut live, true)?;
                    for value in &arguments[1..] {
                        plain(value)?;
                    }
                }
            }
        } else {
            plain(value)?;
        }
        terminated |= value.value_type == Type::Never;
        Ok(())
    };
    match body {
        Body::Statements {
            statements, flow, ..
        } => {
            if let Some(steps) = flow {
                let mut start = 0;
                while start < steps.len() {
                    let end = FlowStep::end(steps, start);
                    let mut groups = BTreeSet::new();
                    for statement in &statements[start..end] {
                        let mut duplicate = None;
                        statement.value().visit(&mut |value| {
                            if let (Type::Group(_), ExpressionKind::Variable(local)) =
                                (&value.value_type, &value.kind)
                                && !groups.insert(*local)
                            {
                                duplicate = Some(value.span);
                            }
                            true
                        });
                        if let Some(span) = duplicate {
                            return Err(Diagnostic::new(
                                "C014",
                                "a parallel group cannot borrow or consume the same Group twice",
                                span,
                            ));
                        }
                    }
                    start = end;
                }
            }
            for statement in statements {
                let binding = match statement {
                    Statement::Assign { local, .. } => Some(*local),
                    _ => None,
                };
                value(statement.value(), flow.is_some(), binding)?;
                match statement {
                    Statement::Check { error, .. } | Statement::NonNull { error, .. } => {
                        value(error, false, None)?
                    }
                    _ => {}
                }
            }
        }
        Body::Rule(rows) => {
            for expression in rows.iter().flat_map(|row| &row.results) {
                value(expression, false, None)?;
            }
        }
        Body::Loop(iteration) => {
            match &iteration.source {
                LoopSource::List(v)
                | LoopSource::Bytes(v)
                | LoopSource::Stream(v)
                | LoopSource::SyncStream(v) => value(v, false, None)?,
                LoopSource::Range(a, b) => {
                    value(a, false, None)?;
                    value(b, false, None)?;
                }
                LoopSource::Walk { seed, update, .. } => {
                    value(seed, false, None)?;
                    value(update, false, None)?;
                }
            }
            for row in &iteration.rows {
                if let Some(fold) = &row.fold {
                    value(&fold.seed, false, None)?;
                }
                if let Some(v) = &row.value {
                    value(v, false, None)?;
                }
            }
        }
        Body::Contract | Body::Dispatch(_) => {}
    }
    if !terminated && let Some(local) = live.first() {
        let mut error = Diagnostic::new(
            "C014",
            "Task must be consumed exactly once before normal exit",
            span,
        );
        error
            .related
            .push((locals[*local].span, "unconsumed Task".into()));
        return Err(error);
    }
    Ok(())
}

fn resource(
    value: &Expression,
    live: &mut BTreeSet<usize>,
    consume: bool,
) -> Result<(), Diagnostic> {
    match &value.kind {
        ExpressionKind::Variable(local) => {
            let valid = if consume {
                live.remove(local)
            } else {
                live.contains(local)
            };
            if !valid {
                return Err(Diagnostic::new(
                    "C014",
                    "Task or Group was already consumed",
                    value.span,
                ));
            }
        }
        ExpressionKind::Builtin(Builtin::Task(TaskOp::Run(_)), arguments) if consume => {
            for value in arguments {
                plain(value)?;
            }
        }
        _ => {
            return Err(Diagnostic::new(
                "C014",
                "expected a named resource or nested run call",
                value.span,
            ));
        }
    }
    Ok(())
}

fn plain(value: &Expression) -> Result<(), Diagnostic> {
    let mut invalid = None;
    value.visit(&mut |child| {
        if matches!(child.value_type, Type::Task(_) | Type::Group(_))
            || matches!(
                child.kind,
                ExpressionKind::Builtin(
                    Builtin::Task(_) | Builtin::Channel(_) | Builtin::Stream(_),
                    _
                )
            )
        {
            invalid = Some(child.span);
        }
        invalid.is_none()
    });
    if let Some(span) = invalid {
        return Err(Diagnostic::new(
            "C014",
            "Task/Group cannot be copied, stored or used in ordinary expressions",
            span,
        ));
    }
    Ok(())
}
