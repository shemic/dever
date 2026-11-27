//! 入队只依赖 Job 声明，不把异步执行目标变成同步调用边或传递其效果。
use super::*;
#[path = "../../../runtime/job/schedule/parse.rs"]
mod cron;
use crate::compiler::project::Role;
impl Types<'_> {
    pub(super) fn jobs(&mut self, declarations: &[ast::Declaration]) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        let mut names = HashSet::new();
        let mut databases = HashMap::new();
        for declaration in declarations {
            if let ast::Declaration::Database { name, span } = declaration
                && self.modules[span.source].role == Role::Api
            {
                if let Err(error) = names::validate(name, Style::Value, *span) {
                    errors.push(error);
                }
                if databases.insert(span.source, name).is_some() {
                    errors.push(Diagnostic::new(
                        "C001",
                        "duplicate API database binding",
                        *span,
                    ));
                }
                if !declarations
                    .iter()
                    .any(|d| matches!(d,ast::Declaration::Job(job) if job.span.source==span.source))
                {
                    errors.push(Diagnostic::new(
                        "C005",
                        "API database binding requires a Job",
                        *span,
                    ));
                }
            }
        }
        for declaration in declarations {
            let ast::Declaration::Job(job) = declaration else {
                continue;
            };
            let module = &self.modules[job.span.source];
            let result = (|| {
                names::validate(&job.name, Style::Function, job.span)?;
                if module.role != Role::Api {
                    return Err(Diagnostic::new(
                        "C003",
                        "Job declarations belong in API files",
                        job.span,
                    ));
                }
                let name = format!("{}.{}.job.{}", module.component, module.domain, job.name);
                if !names.insert(name.clone()) {
                    return Err(Diagnostic::new("C001", "duplicate Job in domain", job.span));
                }
                if job.inputs.len() > 1
                    || !(1..=100).contains(&job.retries)
                    || !(1..=3600000).contains(&job.timeout_ms)
                {
                    return Err(Diagnostic::new(
                        "C005",
                        "Job needs zero or one input, retry 1..100 and timeout 1..3600000",
                        job.span,
                    ));
                }
                let inputs = self.fields(&job.inputs)?;
                for input in &inputs {
                    let model::Type::Named(index) = input.kind else {
                        return Err(Diagnostic::new(
                            "C005",
                            "Job payload requires its own App record",
                            input.span,
                        ));
                    };
                    let definition = &self.definitions[index];
                    let origin = &self.modules[definition.span.unwrap().source];
                    if !matches!(definition.shape, model::Shape::Record(_))
                        || origin.role != Role::App
                        || !origin.same_domain(module)
                    {
                        return Err(Diagnostic::new(
                            "C006",
                            "Job payload requires its own App record",
                            input.span,
                        ));
                    }

                    super::super::wire::collect_types(
                        &input.kind,
                        &self.definitions,
                        input.span,
                        &mut Default::default(),
                    )?;
                    if model::sensitive(&input.kind, &self.definitions, |_| unreachable!()) {
                        return Err(Diagnostic::new(
                            "C005",
                            "Job payload cannot persist Secret",
                            input.span,
                        ));
                    }
                }
                Ok(model::Job {
                    cron: None,
                    name,
                    target: module.reference(&job.target),
                    inputs,
                    database: databases
                        .get(&job.span.source)
                        .map_or("default", |name| name.as_str())
                        .into(),
                    retries: job.retries,
                    timeout_ms: job.timeout_ms,
                    long: job.long,
                    span: job.span,
                })
            })();
            match result {
                Ok(job) => self.jobs.push(job),
                Err(error) => errors.push(error),
            }
        }
        let mut schedules = HashSet::new();
        for declaration in declarations {
            let ast::Declaration::Schedule {
                name,
                cron,
                target,
                span,
            } = declaration
            else {
                continue;
            };
            let module = &self.modules[span.source];
            let result = (|| {
                names::validate(name, Style::Value, *span)?;
                if module.role != Role::Api
                    || !schedules.insert(format!("{}.{}.{name}", module.component, module.domain))
                {
                    return Err(Diagnostic::new(
                        "C005",
                        "schedule requires a unique API name",
                        *span,
                    ));
                }
                cron::parse(cron).map_err(|cause| Diagnostic::new("C005", cause, *span))?;
                let target = module.reference(target);
                let jobs = self
                    .jobs
                    .iter_mut()
                    .filter(|job| job.span.source == span.source && job.target == target)
                    .collect::<Vec<_>>();
                let [job] = jobs.as_slice() else {
                    return Err(Diagnostic::new(
                        "C005",
                        "schedule requires exactly one declared Job for this App target in the same API file",
                        *span,
                    ));
                };
                if !job.inputs.is_empty() || job.cron.is_some() {
                    return Err(Diagnostic::new(
                        "C005",
                        "schedule requires an unscheduled zero-input Job",
                        *span,
                    ));
                }
                jobs.into_iter().next().unwrap().cron = Some(cron.clone());
                Ok(())
            })();
            if let Err(error) = result {
                errors.push(error);
            }
        }
        errors
    }
}
