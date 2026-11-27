//! 静态调用按实例绑定；同一源码位置在不同 handler 绑定中可以指向不同目标。

mod expand;

use crate::compiler::{model::Call, project::Module};
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

pub struct Contract<'a> {
    pub target: usize,
    pub parameter: &'a ast::Field,
    pub span: Span,
    pub forwarded: bool,
}

pub struct Calls<'a> {
    pub dispatches: HashMap<usize, Vec<usize>>,
    pub ports: HashMap<usize, &'a ast::Function>,
    pub functions: Vec<Cow<'a, ast::Function>>,
    pub identities: Vec<String>,
    pub source_names: Vec<String>,
    pub labels: Vec<String>,
    pub edges: Vec<Call>,
    pub outgoing: Vec<Vec<usize>>,
    pub incoming: Vec<Vec<usize>>,
    pub order: Vec<usize>,
    pub by_span: HashMap<(usize, Span), usize>,
    pub walks: HashSet<(usize, Span)>,
    pub by_name: HashMap<String, usize>,
    pub contracts: Vec<Vec<Contract<'a>>>,
    pub diagnostics: Vec<Diagnostic>,
    pub invalid: HashSet<usize>,
    pub concrete: usize,
}

pub fn bind<'a>(
    declarations: &'a [ast::Declaration],
    modules: &[Module],
) -> Result<Calls<'a>, Diagnostic> {
    let calls = analyze(declarations, modules);
    if let Some(error) = calls.diagnostics.first() {
        return Err(error.clone());
    }
    Ok(calls)
}

pub fn analyze<'a>(declarations: &'a [ast::Declaration], modules: &[Module]) -> Calls<'a> {
    expand::analyze(declarations, modules)
}

/// Kahn 顺序保留不依赖环的部分；环及依赖环的定义均不进入可检查顺序。
pub(crate) fn partial_order(
    edges: &[Vec<(usize, Span)>],
    names: &[String],
    problem: &str,
) -> (Vec<usize>, Option<Diagnostic>) {
    let mut incoming = vec![Vec::new(); edges.len()];
    let mut remaining = Vec::new();
    for (source, targets) in edges.iter().enumerate() {
        remaining.push(targets.len());
        for (target, _) in targets {
            incoming[*target].push(source);
        }
    }
    let mut ready = remaining
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .rev()
        .collect::<Vec<_>>();
    let mut result = Vec::with_capacity(edges.len());
    while let Some(target) = ready.pop() {
        result.push(target);
        for source in &incoming[target] {
            remaining[*source] -= 1;
            if remaining[*source] == 0 {
                ready.push(*source);
            }
        }
    }
    if result.len() == edges.len() {
        return (result, None);
    }
    let mut current = remaining.iter().position(|count| *count > 0).unwrap();
    let mut visited = HashMap::new();
    let mut path = Vec::new();
    loop {
        if let Some(start) = visited.insert(current, path.len()) {
            let cycle: &[(usize, Span)] = &path[start..];
            let mut error = Diagnostic::new("C010", problem, cycle[0].1);
            for (source, span) in cycle {
                error.related.push((*span, names[*source].clone()));
            }
            return (result, Some(error));
        }
        let (target, span) = edges[current]
            .iter()
            .find(|(target, _)| remaining[*target] > 0)
            .unwrap();
        path.push((current, *span));
        current = *target;
    }
}
