//! 入队返回 Id；载荷失败先传播，队列失败可 result 捕获，执行目标失败不在入队时发生。
use super::*;
impl Checker<'_> {
    pub(super) fn enqueue(
        &mut self,
        method: &str,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        let module = self.types.module(span.source);
        if module.role != Role::App {
            return Err(Diagnostic::new("C006", "enqueue belongs in App", span));
        }
        let target = arguments
            .first()
            .and_then(|v| v.path())
            .ok_or_else(|| Diagnostic::new("C005", "enqueue requires a static job.name", span))?;
        let Some(name) = target.strip_prefix("job.") else {
            return Err(Diagnostic::new(
                "C005",
                "enqueue requires a local job.name",
                arguments[0].span,
            ));
        };
        let identity = format!("{}.{}.job.{name}", module.component, module.domain);
        let job = self
            .types
            .jobs
            .iter()
            .position(|job| job.name == identity)
            .ok_or_else(|| Diagnostic::new("C004", "unknown Job", arguments[0].span))?;
        let inputs = &self.types.jobs[job].inputs;
        let (mode, values, output) = if method == "enqueueMany" {
            let [_, source] = arguments else {
                return Err(Diagnostic::new(
                    "C005",
                    "enqueueMany requires a Job and one List",
                    span,
                ));
            };
            let (value, fields) = if let [input] = inputs.as_slice() {
                let value = self.expression(source, None)?;
                let fields = self.submission_fields(&value.value_type, input, source.span)?;
                (value, Some(fields))
            } else {
                (
                    self.expression(source, Some(&Type::List(Box::new(Type::Text))))?,
                    None,
                )
            };
            (
                Enqueue::Many(fields),
                vec![value],
                Type::List(Box::new(Type::Id)),
            )
        } else {
            let scheduled = method == "enqueueAt";
            if arguments.len() != inputs.len() + 2 + usize::from(scheduled) {
                return Err(Diagnostic::new(
                    "C005",
                    "enqueue requires job, optional payload, key and optional scheduled time",
                    span,
                ));
            }
            let mut values = Vec::new();
            for (argument, input) in arguments[1..].iter().zip(inputs) {
                values.push(self.field_value(argument, input)?);
            }
            values.push(self.expression(&arguments[1 + inputs.len()], Some(&Type::Text))?);
            let mode = if scheduled {
                values.push(self.expression(arguments.last().unwrap(), Some(&Type::DateTime))?);
                Enqueue::Scheduled
            } else {
                Enqueue::Immediate
            };
            (mode, values, Type::Id)
        };
        let error = self
            .types
            .named("dever.database.Error", span.source)
            .unwrap();
        if propagate {
            self.failures
                .extend((0..10).map(|variant| Failure::Choice(error, variant)));
        }
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::Enqueue { job, error, mode }, values),
            output,
            span,
        ))
    }

    pub(super) fn job_states(
        &mut self,
        arguments: &[ast::Expression],
        span: Span,
        propagate: bool,
    ) -> Result<Expression, Diagnostic> {
        if self.types.module(span.source).role != Role::App
            || !self.types.jobs.iter().any(|job| job.database == "default")
        {
            return Err(Diagnostic::new(
                "C006",
                "dever.job.states requires an App and a default Job queue",
                span,
            ));
        }
        let (ids, system) = match arguments {
            [ids] => (ids, false),
            [ids, scope] if matches!(&scope.kind, ast::ExpressionKind::Literal(ast::Literal::Text(name)) if name == "system") => {
                (ids, true)
            }
            _ => {
                return Err(Diagnostic::new(
                    "C005",
                    "dever.job.states takes List<Id?> and optionally the literal \"system\"",
                    span,
                ));
            }
        };
        let ids = self.expression(
            ids,
            Some(&Type::List(Box::new(Type::Optional(Box::new(Type::Id))))),
        )?;
        let error = self
            .types
            .named("dever.database.Error", span.source)
            .unwrap();
        if propagate {
            self.failures
                .extend((0..10).map(|variant| Failure::Choice(error, variant)));
        }
        Ok(Self::node(
            ExpressionKind::Builtin(Builtin::JobStates { error, system }, vec![ids]),
            Type::Map(Box::new(Type::Id), Box::new(Type::Text)),
            span,
        ))
    }

    fn submission_fields(
        &self,
        kind: &Type,
        input: &Field,
        span: Span,
    ) -> Result<(usize, usize), Diagnostic> {
        let invalid = || {
            Diagnostic::new(
                "C005",
                "enqueueMany items require key: Text and payload satisfying the Job input type and range",
                span,
            )
        };
        let Type::List(item) = kind else {
            return Err(invalid());
        };
        let Type::Named(item) = **item else {
            return Err(invalid());
        };
        let Shape::Record(fields) = &self.types.definitions[item].shape else {
            return Err(invalid());
        };
        let key = fields
            .iter()
            .position(|f| f.name == "key" && f.kind == Type::Text)
            .ok_or_else(invalid)?;
        let payload = fields
            .iter()
            .position(|f| {
                f.name == "payload"
                    && f.kind == input.kind
                    && input.range.is_none_or(|required| {
                        f.range.is_some_and(|actual| required.contains(actual))
                    })
            })
            .ok_or_else(invalid)?;
        self.types.field_access(item, &fields[key], span)?;
        self.types.field_access(item, &fields[payload], span)?;
        Ok((key, payload))
    }
}
