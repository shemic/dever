//! 对已解析定义作规范排版；不通过字符串替换改写表达式或表格含义。

mod comments;
mod expression;
mod flow;
pub use flow::fill_kinds;

use crate::syntax::{ast::*, source::Source};
use expression::{expr, literal, text};
use std::borrow::Cow;

pub fn format(declarations: &[Declaration]) -> String {
    definitions(declarations.iter())
}

pub fn source<'s, 'a>(
    source: &'s Source,
    values: impl IntoIterator<Item = &'a Declaration>,
) -> Cow<'s, str> {
    let formatted = definitions(values);
    if source.comments.is_empty() {
        Cow::Owned(formatted)
    } else if comments::standalone_lines(source, &formatted) {
        Cow::Borrowed(&source.text)
    } else {
        Cow::Owned(comments::restore(source, formatted))
    }
}

pub fn definitions<'a>(values: impl IntoIterator<Item = &'a Declaration>) -> String {
    let definitions = values
        .into_iter()
        .filter(|d| !matches!(d, Declaration::Function(f) if matches!(f.body, Body::Worker { .. })))
        .map(declaration)
        .collect::<Vec<_>>();
    if definitions.is_empty() {
        String::new()
    } else {
        format!("{}\n", definitions.join("\n\n"))
    }
}

fn declaration(declaration: &Declaration) -> String {
    match declaration {
        Declaration::External {
            ecosystem,
            entry,
            files,
            libraries,
            capabilities,
            ..
        } => format!(
            "external {ecosystem} {} {{\n{}\n}}",
            text(entry),
            indent(
                &libraries
                    .iter()
                    .map(|library| format!("lib {}", text(library)))
                    .chain(files.iter().map(|file| format!("file {}", text(file))))
                    .chain(capabilities.iter().map(|c| format!("allow {c}")))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        ),
        Declaration::Relation { name, target, .. } => format!("relation {name} = {target}"),
        Declaration::Rest { model, .. } => format!("rest {model}"),
        Declaration::Sql {
            name,
            inputs,
            outputs,
            value,
            ..
        } => format!(
            "sql {name}{} {} {}",
            signature(inputs),
            signature(outputs),
            expr(value, 0)
        ),
        Declaration::Schedule {
            name, cron, target, ..
        } => format!("schedule {name} = {} = {target}", text(cron)),
        Declaration::Job(job) => format!(
            "{}job {}{} retry({}) timeout({}) = {}",
            if job.long { "long " } else { "" },
            job.name,
            signature(&job.inputs),
            job.retries,
            job.timeout_ms,
            job.target
        ),
        Declaration::Migration { name, steps, .. } => format!(
            "migrate {name} {{\n{}\n}}",
            indent(
                &steps
                    .iter()
                    .map(|step| match step {
                        MigrationStep::Drop(name) => format!("drop {name}"),
                        MigrationStep::Data { before, value } => format!(
                            "{} {}",
                            if *before { "before" } else { "after" },
                            expr(value, 0)
                        ),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        ),
        Declaration::Seed { rows, .. } => format!(
            "seed {{\n{}\n}}",
            indent(
                &rows
                    .iter()
                    .map(|row| expr(row, 0))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        ),
        Declaration::Index { unique, fields, .. } => format!(
            "{}({})",
            if *unique { "unique" } else { "index" },
            fields.join(", ")
        ),
        Declaration::Database { name, .. } => format!("database {name}"),
        Declaration::Constant(value) => constant(value, &value.name),
        Declaration::Setting(value) => setting(value, &value.name),
        Declaration::Type(value) => type_definition(value, false),
        Declaration::AdapterSetting(value) => type_definition(value, true),
        Declaration::Http(entry) => format!(
            "{}{}{} {} = {}",
            match entry.access {
                crate::syntax::ast::Access::Public => "public ",
                crate::syntax::ast::Access::Authenticated => "authenticated ",
                crate::syntax::ast::Access::Protected => "",
            },
            if entry.long { "long " } else { "" },
            entry.method,
            entry.name,
            entry.target
        ),
        Declaration::Command {
            name, target, long, ..
        } => format!("{}cmd {name} = {target}", if *long { "long " } else { "" }),
        Declaration::Function(function) => function_definition(function),
    }
}

fn type_definition(declaration: &TypeDeclaration, adapter_setting: bool) -> String {
    let fields = match &declaration.body {
        TypeBody::Record(fields) => fields.iter().map(field).collect::<Vec<_>>(),
        TypeBody::Choice(variants) => variants
            .iter()
            .map(|variant| {
                let error = if variant.error { "error " } else { "" };
                let fields = if variant.fields.is_empty() {
                    String::new()
                } else {
                    signature(&variant.fields)
                };
                let label = variant
                    .label
                    .as_ref()
                    .map(|value| format!(" = {}", text(value)))
                    .unwrap_or_default();
                let display = variant
                    .display_name
                    .as_ref()
                    .map(|v| format!(" name {}", text(v)))
                    .unwrap_or_default();
                format!("{error}{}{fields}{label}{display}", variant.name)
            })
            .collect(),
    };
    format!(
        "{} {{\n{}\n}}",
        if adapter_setting {
            "setting".into()
        } else {
            format!(
                "{}type {}{}",
                if declaration.global { "global " } else { "" },
                declaration.name,
                declaration
                    .display_name
                    .as_ref()
                    .map(|name| format!(" name {}", text(name)))
                    .unwrap_or_default()
            )
        },
        indent(&fields.join("\n"))
    )
}

fn function_definition(function: &Function) -> String {
    let head = header(function, &function.name);
    if function.block {
        return flow::block(function, &head);
    }
    match &function.body {
        Body::Command {
            entry,
            timeout_ms,
            output_limit,
        } => format!(
            "external command {} {{\n    timeout_ms = {timeout_ms}\n    output_limit = {output_limit}\n}}",
            text(entry)
        ),
        Body::Worker { .. } => head,
        Body::Contract => head,
        Body::Statements(statements) => {
            let body = statements
                .iter()
                .map(statement)
                .collect::<Vec<_>>()
                .join("\n");
            format!("{head} {{\n{}\n}}", indent(&body))
        }
        Body::Flow(steps) => format!("{head}\n{}", flow::table(steps)),
        Body::Loop(iteration) => {
            let mut header = vec![format!(
                "each {} in {}",
                iteration.item,
                expr(&iteration.source, 0)
            )];
            if let Some(limit) = &iteration.parallel {
                header[0].push_str(&format!(" parallel {}", expr(limit, 0)));
            }
            header.extend(iteration.filters.iter().map(|filter| expr(filter, 0)));
            if iteration.sort {
                header.push("sort".into());
            }
            if iteration.take {
                header.push("take".into());
            }
            header.push("result".into());
            let mut rows = vec![header];
            rows.extend(iteration.rows.iter().map(|row| {
                let mut cells = vec![row.output.clone().unwrap_or_else(|| "-".into())];
                cells.extend(row.conditions.iter().map(|condition| {
                    condition
                        .alternatives
                        .iter()
                        .map(pattern)
                        .collect::<Vec<_>>()
                        .join(", ")
                }));
                if iteration.sort {
                    cells.push(
                        row.sort
                            .as_ref()
                            .map_or_else(|| "-".into(), |value| expr(value, 0)),
                    );
                }
                if iteration.take {
                    cells.push(
                        row.take
                            .as_ref()
                            .map_or_else(|| "-".into(), |value| expr(value, 0)),
                    );
                }
                cells.push(if let Some(fold) = &row.fold {
                    format!(
                        "{}({} = {}, {})",
                        row.aggregate.name(),
                        fold.accumulator,
                        expr(&fold.seed, 0),
                        expr(row.value.as_ref().expect("parsed fold update"), 0)
                    )
                } else {
                    format!(
                        "{}{}",
                        row.aggregate.name(),
                        row.value
                            .as_ref()
                            .map(|v| format!(" {}", expr(v, 0)))
                            .unwrap_or_default()
                    )
                });
                cells
            }));
            format!("{head}\n{}", table(&rows))
        }
        Body::Rule(rule) => {
            let mut rows = vec![rule.header.iter().map(|(name, _)| name.clone()).collect()];
            for row in &rule.rows {
                let mut cells = row
                    .name
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>();
                cells.extend(row.conditions.iter().map(|condition| {
                    condition
                        .alternatives
                        .iter()
                        .map(pattern)
                        .collect::<Vec<_>>()
                        .join(", ")
                }));
                cells.extend(row.results.iter().map(|value| {
                    value
                        .as_ref()
                        .map(|value| expr(value, 0))
                        .unwrap_or_else(|| "-".into())
                }));
                rows.push(cells);
            }
            format!("{head}\n{}", table(&rows))
        }
    }
}

fn signature(fields: &[Field]) -> String {
    format!(
        "({})",
        fields.iter().map(field).collect::<Vec<_>>().join(", ")
    )
}

pub fn constant(value: &Constant, name: &str) -> String {
    let kind = value
        .kind
        .as_ref()
        .map(|kind| format!(": {}", type_ref(kind)))
        .unwrap_or_default();
    format!("const {name}{kind} = {}", expr(&value.value, 0))
}

pub fn setting(value: &Field, name: &str) -> String {
    format!("setting {name}: {}", type_ref(&value.kind))
}

pub(crate) fn field(field: &Field) -> String {
    format!(
        "{}{}{}: {}{}",
        if field.private { "private " } else { "" },
        if field.modifiers.iter().any(|(name, _)| name == "owner") {
            "owner "
        } else {
            ""
        },
        field.name,
        type_ref(&field.kind),
        field
            .modifiers
            .iter()
            .map(|(name, value)| if name == "owner" {
                format!(" = {}", expr(value.as_ref().unwrap(), 0))
            } else if matches!(name.as_str(), "create" | "replace" | "search") {
                format!(" {name} = {}", expr(value.as_ref().unwrap(), 0))
            } else {
                format!(
                    " {name}{}",
                    value
                        .as_ref()
                        .map(|v| format!(" {}", expr(v, 0)))
                        .unwrap_or_default()
                )
            })
            .collect::<String>()
    )
}

fn type_ref(kind: &TypeRef) -> String {
    let name = if let Some(handler) = &kind.handler {
        format!(
            "handler{} {}",
            signature(&handler.inputs),
            signature(&handler.outputs)
        )
    } else {
        kind.name.clone()
    };
    let arguments = if kind.arguments.is_empty() {
        String::new()
    } else {
        format!(
            "<{}>",
            kind.arguments
                .iter()
                .map(type_ref)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let bounds = if kind.bounds.is_empty() {
        String::new()
    } else {
        format!(" {}", bound_list(&kind.bounds))
    };
    format!(
        "{}{arguments}{}{}{bounds}",
        name,
        if kind.parameters.is_empty() {
            String::new()
        } else {
            format!("({})", kind.parameters.join(", "))
        },
        if kind.nullable { "?" } else { "" }
    )
}

fn bound_list(bounds: &[Bound]) -> String {
    bounds
        .iter()
        .map(|bound| format!("{} {}", bound.operator, bound.value.replace('_', "")))
        .collect::<Vec<_>>()
        .join(" and ")
}

fn statement(statement: &Statement) -> String {
    match statement {
        Statement::Assign {
            target,
            kind,
            value,
            ..
        } => {
            let kind = kind
                .as_ref()
                .map(|kind| format!(": {}", type_ref(kind)))
                .unwrap_or_default();
            format!("{}{kind} = {}", expr(target, 0), expr(value, 0))
        }
        Statement::Check {
            condition, error, ..
        } => format!("check {} else {}", expr(condition, 0), expr(error, 0)),
        Statement::Action(value) => expr(value, 0),
    }
}

fn pattern(pattern: &Pattern) -> String {
    match pattern {
        Pattern::Any => "-".into(),
        Pattern::Other => "other".into(),
        Pattern::Literal(value) => literal(value),
        Pattern::Range(bounds) => bound_list(bounds),
        Pattern::Variant(name, bindings) if bindings.is_empty() => name.clone(),
        Pattern::Variant(name, bindings) => format!("{name}({})", bindings.join(", ")),
    }
}

fn table(rows: &[Vec<String>]) -> String {
    let widths = (0..rows[0].len())
        .map(|column| {
            let maximum = rows
                .iter()
                .map(|row| row[column].chars().count())
                .max()
                .unwrap();
            if maximum <= 24 && rows.iter().all(|row| !row[column].contains('\n')) {
                maximum
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    rows.iter()
        .map(|row| {
            let cells = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| {
                    format!(
                        "{cell}{}",
                        " ".repeat(width.saturating_sub(cell.chars().count()))
                    )
                })
                .collect::<Vec<_>>()
                .join(" | ");
            format!("| {cells} |")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn indent(value: &str) -> String {
    value
        .lines()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 编辑器和格式化共用源码签名；handler 的静态参数不会因原生特化而从说明中消失。
pub fn header(function: &Function, name: &str) -> String {
    let prefix = match function.body {
        Body::Flow(_) if function.transaction => "transaction flow ",
        Body::Rule(_) => "rule ",
        Body::Flow(_) => "flow ",
        Body::Loop(_) => "loop ",
        _ => "",
    };
    let recover = function
        .recover
        .as_ref()
        .map(|reason| format!(" recover({})", text(reason)))
        .unwrap_or_default();
    let fails = function
        .fails
        .as_ref()
        .map(|kind| format!(" fails {}", type_ref(kind)))
        .unwrap_or_default();
    format!(
        "{prefix}{name}{} {}{fails}{recover}",
        signature(&function.inputs),
        signature(&function.outputs)
    )
}
