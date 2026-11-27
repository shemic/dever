//! 按依赖顺序构造具体程序；被拒绝的定义不会变成可生成的占位函数。

mod auth;
mod entry;
mod flow;
mod fold;
mod handler;
pub(super) mod iteration;
mod iteration_source;
mod job;
mod port;
pub(super) mod rule;
mod statements;
mod upload;

use super::{calls, constants, types::Types, value::Checker};
use crate::compiler::{
    model::*,
    project::{Module, Role},
};
use crate::syntax::{ast, diagnostic::Diagnostic, source::Span};
use std::collections::{BTreeSet, HashMap, HashSet};

// 从入口沿已检查的调用图找违规表达式，保留原函数内的诊断位置。
fn reachable_expression(
    root: usize,
    functions: &[Option<Function>],
    calls: &calls::Calls<'_>,
    mut matches: impl FnMut(&Expression) -> bool,
) -> Option<Span> {
    let mut pending = vec![root];
    let mut seen = HashSet::new();
    while let Some(target) = pending.pop() {
        if !seen.insert(target) {
            continue;
        }
        let mut found = None;
        let mut inspect = |expression: &Expression| {
            expression.visit(&mut |value| {
                if matches(value) {
                    found = Some(value.span);
                }
                true
            });
        };
        match &functions[target].as_ref().unwrap().body {
            Body::Statements { statements, .. } => {
                statements
                    .iter()
                    .map(Statement::value)
                    .for_each(&mut inspect);
            }
            Body::Rule(rows) => rows
                .iter()
                .flat_map(|row| &row.results)
                .for_each(&mut inspect),
            Body::Loop(iteration) => iteration.expressions().for_each(&mut inspect),
            Body::Contract => (),
            Body::Dispatch(dispatch) => dispatch
                .variants
                .iter()
                .map(|v| &v.call)
                .for_each(&mut inspect),
        }
        if found.is_some() {
            return found;
        }
        pending.extend(
            calls.outgoing[target]
                .iter()
                .map(|edge| calls.edges[*edge].target),
        );
    }
    None
}

pub struct Analysis {
    pub generated_start: usize,
    pub http: Vec<HttpEntry>,
    pub jobs: Vec<Job>,
    pub ports: Vec<(ast::Function, usize)>,
    pub settings: Vec<Setting>,
    pub constants: Vec<Option<Constant>>,
    pub concrete: usize,
    pub templates: HashSet<usize>,
    pub definitions: Vec<Definition>,
    pub functions: Vec<Option<Function>>,
    pub commands: Vec<Command>,
    pub calls: Vec<Call>,
    pub order: Vec<usize>,
    pub diagnostics: Vec<Diagnostic>,
    pub excluded_sources: HashSet<usize>,
}

impl Analysis {
    pub fn complete(self) -> Result<Program, Diagnostic> {
        if let Some(error) = self.diagnostics.into_iter().next() {
            return Err(error);
        }
        let generated_start = self.generated_start;
        let concrete = self.concrete;
        let emitted = |index| index < concrete || index >= generated_start;
        let remap = |index| {
            if index >= generated_start {
                concrete + index - generated_start
            } else {
                index
            }
        };
        Ok(Program {
            testing: false,
            http: self
                .http
                .into_iter()
                .map(|mut entry| {
                    entry.function = remap(entry.function);
                    if let Some(rest) = &mut entry.rest
                        && let Some((_, function)) = &mut rest.search
                    {
                        *function = remap(*function);
                    }
                    entry
                })
                .collect(),
            jobs: self.jobs,
            settings: self.settings,
            definitions: self.definitions,
            functions: self
                .functions
                .into_iter()
                .enumerate()
                .filter(|(i, _)| emitted(*i))
                .map(|(_, f)| f.expect("checked function"))
                .collect(),
            commands: self.commands,
            calls: self
                .calls
                .into_iter()
                .filter(|call| emitted(call.caller))
                .map(|mut call| {
                    call.caller = remap(call.caller);
                    call.target = remap(call.target);
                    call
                })
                .collect(),
            order: self
                .order
                .into_iter()
                .filter(|index| emitted(*index))
                .map(remap)
                .collect(),
        })
    }
}

pub fn check(declarations: &[ast::Declaration], modules: &[Module]) -> Result<Program, Diagnostic> {
    analyze(declarations, modules).complete()
}

pub fn analyze(declarations: &[ast::Declaration], modules: &[Module]) -> Analysis {
    let (types, mut diagnostics) = Types::analyze(declarations, modules);
    let mut calls = calls::analyze(declarations, modules);
    let (constants, constant_diagnostics) =
        constants::analyze(declarations, modules, &types, &calls);
    diagnostics.extend(constant_diagnostics);
    let mut functions = (0..calls.functions.len()).map(|_| None).collect::<Vec<_>>();
    diagnostics.append(&mut calls.diagnostics);
    for index in 0..calls.functions.len() {
        if let Err(error) = handler::check(index, &types, &calls) {
            diagnostics.push(error);
            calls.invalid.insert(index);
        }
    }
    for &index in &calls.order {
        if calls.invalid.contains(&index) {
            continue;
        }
        // 依赖失败的定义没有可用合同；不把占位函数交给表达式检查或导航。
        if let Some(call) = calls.outgoing[index]
            .iter()
            .map(|edge| &calls.edges[*edge])
            .find(|call| functions[call.target].is_none())
        {
            let mut error =
                Diagnostic::new("C004", "call depends on an invalid definition", call.site);
            error
                .related
                .push((calls.functions[call.target].span, "invalid target".into()));
            diagnostics.push(error);
            continue;
        }
        match function(index, &types, &calls, &constants, &functions) {
            Ok(function) => functions[index] = Some(function),
            Err(error) => diagnostics.push(error),
        }
    }
    diagnostics.extend(job::check(
        &types.jobs,
        &functions,
        &types.definitions,
        modules,
        &calls,
    ));
    diagnostics.extend(auth::check(&functions, &types.definitions, modules, &calls));
    let mut commands = Vec::new();
    let mut names = HashMap::<String, usize>::new();
    for declaration in declarations {
        if let ast::Declaration::Command { name, span, .. } = declaration {
            let module = &modules[span.source];
            *names
                .entry(format!("{}.{}.{name}", module.component, module.domain))
                .or_default() += 1;
        }
    }
    for declaration in declarations {
        if matches!(declaration, ast::Declaration::Command { .. }) {
            match entry::command(declaration, modules, &calls, &functions, &types, &names) {
                Ok(command) => commands.push(command),
                Err(error) => diagnostics.push(error),
            }
        }
    }
    let (mut http, errors) = entry::http(
        declarations,
        modules,
        &calls,
        &functions,
        &types.definitions,
    );
    diagnostics.extend(errors);
    let (excluded_sources, error) = super::dependencies::analyze(
        &types.definitions,
        &functions,
        &constants.values,
        &constants.settings,
        modules,
        &calls,
    );
    diagnostics.extend(error);
    for function in &mut functions {
        if function
            .as_ref()
            .is_some_and(|f| excluded_sources.contains(&f.signature.span.source))
        {
            *function = None;
        }
    }
    http.retain(|entry| functions[entry.function].is_some());
    commands.retain(|command| functions[command.function].is_some());
    let generated_start = functions.len();
    let (rest, errors) = entry::rest::build(
        declarations,
        &types,
        &mut calls,
        &constants,
        &functions,
        &mut http,
    );
    diagnostics.extend(errors);
    functions.extend(rest.into_iter().map(Some));
    calls.order.extend(generated_start..functions.len());
    let edges = calls
        .edges
        .into_iter()
        .filter(|call| functions[call.caller].is_some() && functions[call.target].is_some())
        .collect();
    let mut ports = calls
        .ports
        .into_iter()
        .filter(|(target, _)| functions[*target].is_some())
        .map(|(target, port)| (port.clone(), target))
        .collect::<Vec<_>>();
    ports.sort_by_key(|(_, target)| *target);
    Analysis {
        generated_start,
        http,
        jobs: types.jobs,
        ports,
        settings: constants.settings,
        constants: constants.values,
        concrete: calls.concrete,
        templates: calls
            .by_name
            .values()
            .filter(|&&index| index >= calls.concrete)
            .copied()
            .collect(),
        definitions: types.definitions,
        functions,
        commands,
        calls: edges,
        order: calls.order,
        diagnostics,
        excluded_sources,
    }
}

fn function(
    index: usize,
    types: &Types<'_>,
    calls: &calls::Calls<'_>,
    constants: &constants::Constants<'_>,
    functions: &[Option<Function>],
) -> Result<Function, Diagnostic> {
    let declaration = calls.functions[index].as_ref();
    if declaration.transaction && types.module(declaration.span.source).role != Role::App {
        return Err(Diagnostic::new(
            "C003",
            "transaction flow belongs in app",
            declaration.span,
        ));
    }
    let inputs = types.inputs(&declaration.inputs)?;
    let outputs = types.fields(&declaration.outputs)?;
    if declaration
        .recover
        .as_ref()
        .is_some_and(|reason| reason.trim().is_empty())
    {
        return Err(Diagnostic::new(
            "C011",
            "recovery requires a concrete business reason",
            declaration.span,
        ));
    }
    let signature = Signature {
        name: calls.identities[index].clone(),
        source_name: calls.source_names[index].clone(),
        label: calls.labels[index].clone(),
        inputs,
        outputs,
        span: declaration.span,
    };
    let mut checker = Checker {
        constants,
        constant_references: Vec::new(),
        test_settings: false,
        setting_references: Vec::new(),
        allow_settings: true,
        caller: index,
        unknown_failures: matches!(declaration.body, ast::Body::Contract)
            && !calls.dispatches.contains_key(&index),
        types,
        calls,
        functions,
        locals: signature.inputs.clone(),
        names: signature
            .inputs
            .iter()
            .enumerate()
            .map(|(index, input)| (input.name.clone(), index))
            .collect(),
        ranges: HashMap::new(),
        bools: HashMap::new(),
        variants: HashMap::new(),
        failures: signature
            .inputs
            .iter()
            .any(|f| f.input_contract().is_some_and(|c| c.length.is_some()))
            .then_some(Failure::Api(ApiError::Invalid))
            .into_iter()
            .collect(),
        contracts: signature
            .outputs
            .iter()
            .map(|field| (field.name.clone(), field.clone()))
            .collect(),
    };
    let body = match &declaration.body {
        ast::Body::Contract if calls.dispatches.contains_key(&index) => {
            port::dispatch(index, &signature, &mut checker)?
        }
        ast::Body::Worker {
            ecosystem,
            entry,
            files,
            libraries,
            capabilities,
        } => port::worker(
            &signature,
            &mut checker,
            ecosystem,
            entry,
            files,
            libraries,
            capabilities,
        )?,
        ast::Body::Command {
            entry,
            timeout_ms,
            output_limit,
        } => port::command(&signature, &mut checker, entry, *timeout_ms, *output_limit)?,
        ast::Body::Contract => Body::Contract,
        ast::Body::Statements(statements) => {
            statements::check(&mut checker, &signature, statements, None)?
        }
        ast::Body::Rule(rule) => rule::check(&mut checker, declaration, &signature, rule)?,
        ast::Body::Flow(steps) => flow::check(&mut checker, &signature, steps)?,
        ast::Body::Loop(iteration) => Body::Loop(Box::new(iteration::check(
            &mut checker,
            &signature.outputs,
            iteration,
        )?)),
    };
    upload::check(&signature, &body, &checker)?;
    super::value::task::check(&body, &checker.locals, signature.span)?;
    let effects = super::effects::check(
        &body,
        types.module(declaration.span.source),
        functions,
        declaration.transaction,
    )?;
    if let Some(contract) = calls.ports.get(&index) {
        port::check(contract, types, &signature, &checker.failures)?;
    }
    if effects.suspends
        && signature.inputs.iter().any(|field| {
            !transferable(&field.kind, &types.definitions, |index| {
                &functions[index].as_ref().unwrap().signature.outputs
            })
        })
    {
        return Err(Diagnostic::new(
            "C014",
            "suspending calls cannot retain synchronous Stream inputs; create and consume the stream inside a synchronous blocking call",
            signature.span,
        ));
    }
    let mut failure_summary = super::failure::check(
        &signature,
        &checker.locals,
        &body,
        declaration.recover.is_some(),
        &types.definitions,
        functions,
        &types.error_types,
    )?;
    if matches!(&body, Body::Loop(iteration) if iteration.parallel.is_some())
        && (!checker.failures.is_empty() || checker.unknown_failures)
    {
        failure_summary.interrupted.extend(
            failure_summary
                .inputs
                .iter()
                .flat_map(|value| value.tokens.iter().copied()),
        );
    }
    let adapter_setting = port::setting(index, &checker);
    let uses_settings = checker.test_settings
        || matches!(body, Body::Dispatch(_))
        || checker
            .setting_references
            .iter()
            .any(|(index, _)| Some(*index) != adapter_setting)
        || calls.outgoing[index].iter().any(|edge| {
            functions[calls.edges[*edge].target]
                .as_ref()
                .expect("checked callee")
                .uses_settings
        });
    Ok(Function {
        test_trace: false,
        transaction: declaration.transaction,
        effects,
        setting_references: checker.setting_references,
        uses_settings,
        adapter_setting,
        constant_references: checker.constant_references,
        signature,
        locals: checker.locals,
        body,
        failures: checker.failures,
        failure_summary,
        unknown_failures: checker.unknown_failures,
    })
}
