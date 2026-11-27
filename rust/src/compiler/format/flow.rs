//! 格式化只填未声明的 kind，种类来自同一检查结果，不另写调用解析器。

use super::*;
use crate::compiler::{check::program, model, project::Project};
use crate::syntax::diagnostic::Diagnostic;
use std::collections::HashMap;

pub fn fill_kinds(project: &mut Project) -> Result<(), Diagnostic> {
    let missing = project.declarations.iter().any(|declaration| {
        matches!(declaration, Declaration::Function(Function { body: Body::Flow(steps), block: f_block, .. }) if !*f_block && steps.iter().any(|step| step.kind.is_none()))
    });
    if !missing {
        return Ok(());
    }
    // 不检查排版、不启动构建；未调用的 handler 模板也按其声明合同填列。
    let analysis = program::analyze(&project.declarations, &project.modules);
    if let Some(error) = analysis.diagnostics.into_iter().next() {
        return Err(error);
    }
    let mut kinds = HashMap::new();
    for function in analysis.functions.iter().flatten() {
        if let model::Body::Statements {
            flow: Some(steps), ..
        } = &function.body
        {
            for step in steps {
                kinds.insert(step.span, step.kind);
            }
        }
    }
    for declaration in &mut project.declarations {
        if let Declaration::Function(Function {
            body: Body::Flow(steps),
            block: false,
            ..
        }) = declaration
        {
            for step in steps {
                if step.kind.is_none() {
                    step.kind = Some(kinds[&step.span]);
                }
            }
        }
    }
    Ok(())
}

pub(super) fn table(steps: &[FlowStep]) -> String {
    let mut rows = vec![vec!["step".into(), "kind".into(), "do".into()]];
    let parallel = steps.iter().any(|step| step.parallel.is_some());
    if parallel {
        rows[0].insert(2, "parallel".into());
    }
    for step in steps {
        let (binding, action) = match &step.statement {
            Statement::Assign {
                target,
                kind,
                value,
                ..
            } => {
                let annotation = kind
                    .as_ref()
                    .map(|kind| format!(": {}", type_ref(kind)))
                    .unwrap_or_default();
                (format!("{}{annotation}", expr(target, 0)), expr(value, 0))
            }
            Statement::Check {
                condition, error, ..
            } => (
                "-".into(),
                format!("{} else {}", expr(condition, 0), expr(error, 0)),
            ),
            Statement::Action(value) => ("-".into(), expr(value, 0)),
        };
        let mut row = vec![
            binding,
            step.kind.map_or("-", StepKind::name).into(),
            action,
        ];
        if parallel {
            row.insert(2, step.parallel.as_deref().unwrap_or("-").into());
        }
        rows.push(row);
    }
    super::table(&rows)
}

pub(super) fn block(f: &Function, head: &str) -> String {
    match &f.body {
        Body::Flow(steps) => format!(
            "{head} {{\n{}\n}}",
            indent(
                &steps
                    .iter()
                    .map(|s| statement(&s.statement))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        ),
        Body::Loop(l) => format!(
            "{head}\n{}",
            iteration(
                l,
                match f.outputs.as_slice() {
                    [one] => Some(one.name.as_str()),
                    _ => None,
                }
            )
        ),
        Body::Rule(rule) => format!("{head}\n{}", rule_block(rule)),
        _ => unreachable!("block function body"),
    }
}

pub(super) fn rule_block(rule: &Rule) -> String {
    let columns = &rule.selectors;
    let group = |items: Vec<String>| {
        if items.len() == 1 {
            items.into_iter().next().unwrap()
        } else {
            format!("({})", items.join(", "))
        }
    };
    let selector = group(columns.iter().map(|i| rule.header[*i].0.clone()).collect());
    let rows = rule
        .rows
        .iter()
        .map(|r| {
            let conditions = group(
                columns
                    .iter()
                    .map(|i| {
                        r.conditions[*i]
                            .alternatives
                            .iter()
                            .map(pattern)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .collect(),
            );
            format!(
                "{conditions} => {}",
                r.results
                    .iter()
                    .map(|v| expr(v.as_ref().unwrap(), 0))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{selector} {{\n{}\n}}", indent(&rows))
}

// 选择器后的大括号属于循环或规则；裸露的记录构造需要括号划定边界。
fn block_selector(value: &Expression) -> String {
    fn exposed_record(value: &Expression) -> bool {
        match &value.kind {
            ExpressionKind::Record(..) => true,
            ExpressionKind::Field(inner, _)
            | ExpressionKind::Call(inner, _)
            | ExpressionKind::Unary(_, inner) => exposed_record(inner),
            ExpressionKind::Binary(_, left, right) => exposed_record(left) || exposed_record(right),
            _ => false,
        }
    }
    let text = expr(value, 0);
    if exposed_record(value) {
        format!("({text})")
    } else {
        text
    }
}

pub(super) fn iteration(l: &Loop, implicit: Option<&str>) -> String {
    let rows = l
        .rows
        .iter()
        .map(|r| {
            let prefix = r
                .output
                .as_deref()
                .filter(|name| Some(*name) != implicit)
                .map_or_else(String::new, |name| format!("{name} = "));
            let name = r.aggregate.name();
            let action = if let Some(fold) = &r.fold {
                format!(
                    "{name}({} = {}, {})",
                    fold.accumulator,
                    expr(&fold.seed, 0),
                    expr(r.value.as_ref().unwrap(), 0)
                )
            } else {
                format!(
                    "{name}{}",
                    r.value
                        .as_ref()
                        .map(|v| format!(" {}", expr(v, 0)))
                        .unwrap_or_default()
                )
            };
            match &r.guard {
                Some((condition, take)) => format!(
                    "{prefix}rule {} {{\n{}\n}}",
                    block_selector(condition),
                    indent(&format!("{take} => {action}\n{} => skip", !take))
                ),
                None => format!("{prefix}{action}"),
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "{} in {} {{\n{}\n}}",
        l.item,
        block_selector(&l.source),
        indent(&rows)
    )
}
