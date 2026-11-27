//! 队列处理器独立验收：参数匹配、零输出、普通事务与 long 显式事务。
use super::*;
pub(super) fn check(
    jobs: &[Job],
    functions: &[Option<Function>],
    definitions: &[Definition],
    modules: &[Module],
    calls: &calls::Calls<'_>,
) -> Vec<Diagnostic> {
    jobs.iter()
        .filter_map(|job| {
            let result = (|| {
                let invalid = |message| Diagnostic::new("C005", message, job.span);
                let &target = calls
                    .by_name
                    .get(&job.target)
                    .ok_or_else(|| invalid("unknown Job target"))?;
                if target >= calls.concrete {
                    return Err(invalid("Job target cannot require a static handler"));
                }
                let function = functions[target]
                    .as_ref()
                    .ok_or_else(|| invalid("invalid Job target"))?;
                if function.effects.authorization_write {
                    return Err(invalid(
                        "authorization changes require an ordinary protected HTTP write entry",
                    ));
                }
                if function.effects.session || function.effects.request {
                    return Err(invalid(
                        "Job cannot use HTTP request context, issue tokens or change Cookies",
                    ));
                }
                if job.cron.is_some() && function.effects.identity {
                    return Err(invalid("scheduled System Job cannot read a user identity"));
                }
                let origin = &modules[function.signature.span.source];
                if origin.role != Role::App || !origin.same_domain(&modules[job.span.source]) {
                    return Err(invalid("Job target must be an App in the same domain"));
                }
                if !function.signature.outputs.is_empty()
                    || function.signature.inputs.len() != job.inputs.len()
                    || function
                        .signature
                        .inputs
                        .iter()
                        .zip(&job.inputs)
                        .any(|(target, input)| {
                            target.kind != input.kind || target.range != input.range
                        })
                {
                    return Err(invalid(
                        "Job target requires matching inputs and no outputs",
                    ));
                }
                super::super::wire::signature(&function.signature, definitions, job.span, false)?;
                if job.long {
                    super::super::effects::long_entry(target, functions, job.span)?;
                } else if !function.effects.transaction_safe() {
                    return Err(Diagnostic::new(
                        "C013",
                        "ordinary Job is transactional; external effects require long job",
                        job.span,
                    ));
                }
                if !job.long {
                    queue_database(job, target, jobs, functions, definitions, calls)?;
                }
                Ok(())
            })();
            result.err()
        })
        .collect()
}

// 普通 Job 的确认与业务共用事务，不能到另一个命名库执行后才报错。
fn queue_database(
    job: &Job,
    root: usize,
    jobs: &[Job],
    functions: &[Option<Function>],
    definitions: &[Definition],
    calls: &calls::Calls<'_>,
) -> Result<(), Diagnostic> {
    let invalid = reachable_expression(root, functions, calls, |value| {
        let database = match &value.kind {
            ExpressionKind::Builtin(Builtin::Database { record, .. }, _) => {
                &definitions[*record].model.as_ref().unwrap().database
            }
            ExpressionKind::Builtin(Builtin::JobStates { .. }, _) => {
                return job.database != "default";
            }
            ExpressionKind::Builtin(Builtin::Enqueue { job, .. }, _) => &jobs[*job].database,
            _ => return false,
        };
        *database != job.database
    });
    if let Some(span) = invalid {
        let mut error = Diagnostic::new("C013", "ordinary Job must use its queue database", span);
        error.related.push((job.span, "Job queue binding".into()));
        return Err(error);
    }
    Ok(())
}
