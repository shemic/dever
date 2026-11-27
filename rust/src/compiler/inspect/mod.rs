//! 导航来自同一份已检查程序；文件摘要与 UTF-16 位置绑定已保存的源码。

mod database;
mod docs;
mod flow;
mod http;
mod job;
mod links;
mod markdown;
mod settings;
mod wire;

use super::{
    check::program::{self, Analysis},
    model::*,
    project::Project,
};
use crate::syntax::diagnostic::Diagnostic;
use crate::syntax::source::{Source, Span};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

#[derive(Serialize)]
pub struct File {
    pub path: String,
    pub sha256: String,
}
#[derive(Serialize)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}
pub struct Location {
    pub file: usize,
    pub start: Position,
    pub end: Position,
}
#[derive(Serialize)]
pub struct Symbol {
    pub source_name: String,
    pub id: usize,
    pub name: String,
    pub kind: &'static str,
    pub declarations: Vec<Location>,
    pub signatures: Vec<String>,
}
#[derive(Serialize)]
pub struct Edge {
    pub caller: usize,
    pub callee: usize,
    pub kind: &'static str,
    pub site: Location,
}
#[derive(Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub message: String,
    pub location: Location,
    pub related: Vec<(Location, String)>,
}

#[derive(Serialize)]
pub struct Index {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub worker_contracts: Vec<serde_json::Value>,
    pub coverage: &'static str,
    pub files: Vec<File>,
    #[serde(serialize_with = "wire::symbols")]
    pub symbols: Vec<Symbol>,
    pub calls: Vec<Edge>,
    pub diagnostics: Vec<Issue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<flow::Flow>,
    pub documentation: Vec<docs::Description>,
    pub documentation_files: Vec<File>,
    pub documentation_errors: Vec<String>,
}

pub fn location(sources: &[Source], span: Span) -> Location {
    let source = &sources[span.source];
    let (line, character) = source.editor_position(span.start);
    let start = Position { line, character };
    let (line, character) = source.editor_position(span.end);
    Location {
        file: span.source,
        start,
        end: Position { line, character },
    }
}

pub fn analyze(
    project: &Project,
    symbol: Option<&str>,
    depth: usize,
    all_flows: bool,
) -> Result<Index, Box<dyn std::error::Error>> {
    project.stage_standard_sources()?;
    let mut diagnostics = project.diagnostics.clone();
    let mut analysis = program::analyze(&project.declarations, &project.modules);
    diagnostics.append(&mut analysis.diagnostics);
    let mut index = index(project, &analysis, &diagnostics);
    docs::read(project, &mut index)?;
    if let Some(symbol) = symbol {
        index.select(symbol, depth)?;
    }
    if symbol.is_some() || all_flows {
        let selected = index.symbols.iter().map(|symbol| symbol.id).collect();
        index.flows = flow::build(&analysis, &project.sources, &selected);
        http::flows(project, &analysis, &mut index);
        job::flows(project, &analysis, &mut index);
    }
    Ok(index)
}

fn index(project: &Project, program: &Analysis, diagnostics: &[Diagnostic]) -> Index {
    let contracts = program
        .functions
        .iter()
        .flatten()
        .flat_map(|f| match &f.body {
            Body::Statements { statements, .. } => statements.as_slice(),
            _ => &[],
        })
        .filter_map(|s| match &s.value().kind {
            ExpressionKind::Builtin(Builtin::Worker { contract, .. }, _) => Some(contract.as_str()),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    let mut index = Index {
        worker_contracts: contracts
            .into_iter()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect(),
        coverage: "Checked functions, rules, sequential and parallel flows, loops, constants, settings, types and CMD/HTTP bindings. Static references, not a runtime trace.",
        files: project
            .sources
            .iter()
            .map(|source| File {
                path: source.path.to_string_lossy().into_owned(),
                sha256: format!("{:x}", Sha256::digest(source.text.as_bytes())),
            })
            .collect(),
        symbols: Vec::new(),
        calls: Vec::new(),
        flows: Vec::new(),
        documentation: Vec::new(),
        documentation_files: Vec::new(),
        documentation_errors: Vec::new(),
        diagnostics: diagnostics
            .iter()
            .map(|error| Issue {
                code: error.code,
                message: error.message.clone(),
                location: location(&project.sources, error.span),
                related: error
                    .related
                    .iter()
                    .map(|(span, message)| (location(&project.sources, *span), message.clone()))
                    .collect(),
            })
            .collect(),
    };
    let declarations = project
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            crate::syntax::ast::Declaration::Function(function) => Some((function.span, function)),
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    for (id, function) in program
        .functions
        .iter()
        .enumerate()
        .filter(|(id, _)| {
            *id < program.concrete
                || *id >= program.generated_start
                || program.templates.contains(id)
        })
        .filter_map(|(id, function)| function.as_ref().map(|function| (id, function)))
    {
        let name = if id < program.concrete || id >= program.generated_start {
            &function.signature.label
        } else {
            &function.signature.source_name
        };
        index.symbols.push(Symbol {
            id,
            name: name.clone(),
            source_name: function.signature.source_name.clone(),
            kind: if id >= program.concrete && id < program.generated_start {
                "template"
            } else {
                match function.body {
                    Body::Contract => unreachable!("abstract handler"),
                    Body::Dispatch(_) => "port",
                    Body::Rule(_) => "rule",
                    Body::Loop(_) => "loop",
                    Body::Statements { flow: Some(_), .. } => "flow",
                    Body::Statements { .. } => "function",
                }
            },
            declarations: vec![location(&project.sources, function.signature.span)],
            signatures: vec![if id >= program.generated_start {
                super::format::definitions(
                    project
                        .declarations
                        .iter()
                        .filter(|d| d.span() == function.signature.span),
                )
            } else {
                super::format::header(declarations[&function.signature.span], name)
            }],
        });
    }
    index.calls.extend(
        program
            .calls
            .iter()
            .filter(|call| call.caller < program.concrete || call.caller >= program.generated_start)
            .map(|call| Edge {
                caller: call.caller,
                callee: call.target,
                kind: if call.through_handler {
                    "handler"
                } else {
                    "call"
                },
                site: location(&project.sources, call.site),
            }),
    );
    for (offset, definition, span) in program
        .definitions
        .iter()
        .enumerate()
        .filter_map(|(offset, definition)| definition.span.map(|span| (offset, definition, span)))
        .filter(|(_, _, span)| !program.excluded_sources.contains(&span.source))
    {
        index.symbols.push(Symbol {
            id: program.functions.len() + offset,
            name: definition.name.clone(),
            source_name: definition.name.clone(),
            kind: "type",
            declarations: vec![location(&project.sources, span)],
            signatures: vec![format!("type {}", definition.name)],
        });
    }
    for (offset, command) in program.commands.iter().enumerate() {
        let id = program.functions.len() + program.definitions.len() + offset;
        index.symbols.push(Symbol {
            id,
            name: command.name.clone(),
            source_name: command.name.clone(),
            kind: "command",
            declarations: vec![location(&project.sources, command.span)],
            signatures: vec![format!(
                "cmd {} = {}",
                command.name,
                program.functions[command.function]
                    .as_ref()
                    .expect("checked entry")
                    .signature
                    .name
            )],
        });
        index.calls.push(Edge {
            caller: id,
            callee: command.function,
            kind: "entry",
            site: location(&project.sources, command.span),
        });
    }
    job::append(project, program, &mut index);
    constants(project, program, &mut index);
    settings::append(project, program, &mut index);
    ports(project, program, &mut index);
    database::append(project, program, &mut index);
    http::append(project, program, &mut index);
    index
}

fn ports(project: &Project, program: &Analysis, index: &mut Index) {
    let first = index
        .symbols
        .iter()
        .map(|symbol| symbol.id)
        .max()
        .map_or(0, |id| id + 1);
    for (offset, (contract, implementation)) in program.ports.iter().enumerate() {
        if let Some((caller, _)) = program.functions.iter().enumerate().find(|(_, function)| {
            function.as_ref().is_some_and(|f| {
                f.signature.span == contract.span && matches!(f.body, Body::Dispatch(_))
            })
        }) {
            for call in &mut index.calls {
                if call.caller == caller && call.callee == *implementation {
                    call.kind = "implementation";
                }
            }
            continue;
        }
        let id = first + offset;
        let name = project.modules[contract.span.source].qualify(&contract.name);
        for call in &mut index.calls {
            if call.callee == *implementation {
                call.callee = id;
            }
        }
        index.symbols.push(Symbol {
            id,
            name: name.clone(),
            source_name: name.clone(),
            kind: "port",
            declarations: vec![location(&project.sources, contract.span)],
            signatures: vec![super::format::header(contract, &name)],
        });
        index.calls.push(Edge {
            caller: id,
            callee: *implementation,
            kind: "implementation",
            site: location(
                &project.sources,
                program.functions[*implementation]
                    .as_ref()
                    .unwrap()
                    .signature
                    .span,
            ),
        });
    }
}

fn constants(project: &Project, program: &Analysis, index: &mut Index) {
    let first = program.functions.len()
        + program.definitions.len()
        + program.commands.len()
        + program.jobs.len();
    let declarations = project
        .declarations
        .iter()
        .filter_map(|declaration| match declaration {
            crate::syntax::ast::Declaration::Constant(value) => Some((value.span, value)),
            _ => None,
        })
        .collect::<HashMap<_, _>>();
    for (offset, constant) in program
        .constants
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.as_ref().map(|c| (i, c)))
    {
        if program.excluded_sources.contains(&constant.span.source) {
            continue;
        }
        index.symbols.push(Symbol {
            id: first + offset,
            name: constant.name.clone(),
            source_name: constant.name.clone(),
            kind: "constant",
            declarations: vec![location(&project.sources, constant.span)],
            signatures: vec![super::format::constant(
                declarations[&constant.span],
                &constant.name,
            )],
        });
    }
    let visible = index.symbols.iter().map(|s| s.id).collect::<BTreeSet<_>>();
    let owners = program
        .functions
        .iter()
        .enumerate()
        .filter_map(|(id, value)| value.as_ref().map(|f| (id, &f.constant_references)))
        .chain(
            program
                .constants
                .iter()
                .enumerate()
                .filter_map(|(id, value)| value.as_ref().map(|c| (first + id, &c.references))),
        );
    for (caller, references) in owners {
        for &(constant, span) in references {
            let callee = first + constant;
            if visible.contains(&caller) && visible.contains(&callee) {
                index.calls.push(Edge {
                    caller,
                    callee,
                    kind: "reference",
                    site: location(&project.sources, span),
                });
            }
        }
    }
}

impl Index {
    pub fn select(&mut self, name: &str, depth: usize) -> Result<(), String> {
        let ids = self
            .symbols
            .iter()
            .filter(|symbol| symbol.name == name || symbol.source_name == name)
            .map(|symbol| symbol.id)
            .collect::<BTreeSet<_>>();
        if ids.is_empty() {
            return Err(format!("unknown symbol {name}"));
        }
        let mut adjacent = HashMap::<usize, Vec<usize>>::new();
        for (index, edge) in self.calls.iter().enumerate() {
            adjacent.entry(edge.caller).or_default().push(index);
            adjacent.entry(edge.callee).or_default().push(index);
        }
        let mut selected = ids;
        let mut edges = BTreeSet::new();
        let mut frontier = selected.iter().copied().collect::<Vec<_>>();
        for _ in 0..depth {
            let mut next = Vec::new();
            for id in frontier {
                for &edge in adjacent.get(&id).into_iter().flatten() {
                    edges.insert(edge);
                    for target in [self.calls[edge].caller, self.calls[edge].callee] {
                        if selected.insert(target) {
                            next.push(target);
                        }
                    }
                }
            }
            frontier = next;
            if frontier.is_empty() {
                break;
            }
        }
        self.symbols.retain(|symbol| selected.contains(&symbol.id));
        let names = self
            .symbols
            .iter()
            .map(|symbol| symbol.source_name.as_str())
            .collect::<BTreeSet<_>>();
        self.documentation
            .retain(|description| names.contains(description.symbol.as_str()));
        let mut index = 0;
        self.calls.retain(|_| {
            let keep = edges.contains(&index);
            index += 1;
            keep
        });
        Ok(())
    }

    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut output = format!("{}\n", self.coverage);
        let names = self
            .symbols
            .iter()
            .map(|symbol| (symbol.id, symbol.name.as_str()))
            .collect::<HashMap<_, _>>();
        for symbol in &self.symbols {
            writeln!(output, "{} [{}]", symbol.name, symbol.kind).unwrap();
        }
        for edge in &self.calls {
            writeln!(
                output,
                "{} -> {} [{}]",
                names[&edge.caller], names[&edge.callee], edge.kind
            )
            .unwrap();
        }
        for error in &self.diagnostics {
            writeln!(output, "{}: {}", error.code, error.message).unwrap();
        }
        for error in &self.documentation_errors {
            writeln!(output, "{error}").unwrap();
        }
        output
    }
}
