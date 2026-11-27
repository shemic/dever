//! Job 与入队在阅读索引中单独连线；不伪造同步调用和效果传播。
mod lifecycle;
use super::*;
use crate::compiler::model::{Body, Builtin, ExpressionKind, Statement};
pub(super) use lifecycle::append as flows;
pub(super) fn append(project: &Project, program: &Analysis, index: &mut Index) {
    let first = program.functions.len() + program.definitions.len() + program.commands.len();
    for (offset, job) in program.jobs.iter().enumerate() {
        let Some(target) = program
            .functions
            .iter()
            .position(|f| f.as_ref().is_some_and(|f| f.signature.name == job.target))
        else {
            continue;
        };
        let id = first + offset;
        index.symbols.push(Symbol {
            id,
            name: job.name.clone(),
            source_name: job.name.clone(),
            kind: "job",
            declarations: vec![location(&project.sources, job.span)],
            signatures: vec![format!(
                "{}job {} retry({}) timeout({}) = {}",
                if job.long { "long " } else { "" },
                job.name,
                job.retries,
                job.timeout_ms,
                job.target
            )],
        });
        index.calls.push(Edge {
            caller: id,
            callee: target,
            kind: "entry",
            site: location(&project.sources, job.span),
        });
    }
    for (caller, function) in program.functions.iter().enumerate() {
        let Some(function) = function else { continue };
        let expressions = match &function.body {
            Body::Statements { statements, .. } => {
                statements.iter().map(Statement::value).collect::<Vec<_>>()
            }
            Body::Rule(rows) => rows.iter().flat_map(|r| &r.results).collect(),
            Body::Loop(iteration) => iteration.expressions().collect(),
            Body::Contract => Vec::new(),
            Body::Dispatch(dispatch) => dispatch.variants.iter().map(|v| &v.call).collect(),
        };
        for expression in expressions {
            expression.visit(&mut |value| {
                if let ExpressionKind::Builtin(Builtin::Enqueue { job, .. }, _) = value.kind
                    && index.symbols.iter().any(|s| s.id == first + job)
                {
                    index.calls.push(Edge {
                        caller,
                        callee: first + job,
                        kind: "enqueue",
                        site: location(&project.sources, value.span),
                    });
                }
                true
            });
        }
    }
}
