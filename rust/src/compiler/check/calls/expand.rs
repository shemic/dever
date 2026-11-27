//! 只展开实际使用的静态组合；未调用模板另用声明原型检查，不输出这些检查实例。

mod ports;
mod resolve;

use super::*;
use crate::compiler::project::Role;
use crate::syntax::names::{self, Style};
use sha2::{Digest, Sha256};

struct Expander<'a, 'm> {
    graph: Calls<'a>,
    templates: Vec<&'a ast::Function>,
    names: HashMap<String, usize>,
    modules: &'m [Module],
    invalid: HashSet<usize>,
    templates_for: Vec<Option<usize>>,
    bindings: Vec<HashMap<String, usize>>,
    cache: HashMap<(usize, Vec<usize>), usize>,
    cursor: usize,
    ports: HashMap<usize, &'a ast::Function>,
}

pub(super) fn analyze<'a>(declarations: &'a [ast::Declaration], modules: &[Module]) -> Calls<'a> {
    let implementations = declarations
        .iter()
        .filter_map(|d| match d {
            ast::Declaration::Function(f)
                if modules[f.span.source].role == Role::Adapter && f.name.starts_with("port.") =>
            {
                Some(format!(
                    "{}.{}.{}",
                    modules[f.span.source].component, modules[f.span.source].domain, f.name
                ))
            }
            _ => None,
        })
        .fold(HashMap::<String, usize>::new(), |mut counts, name| {
            *counts.entry(name).or_default() += 1;
            counts
        });
    let templates = declarations
        .iter()
        .filter_map(|d| match d {
            ast::Declaration::Function(f)
                if !matches!(f.body, ast::Body::Contract)
                    || implementations
                        .get(&modules[f.span.source].qualify(&f.name))
                        .is_some_and(|n| *n > 1) =>
            {
                Some(f)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let mut names = HashMap::new();
    let mut invalid = HashSet::new();
    let mut diagnostics = Vec::new();
    check_templates(
        &templates,
        modules,
        &mut names,
        &mut invalid,
        &mut diagnostics,
    );
    for (index, function) in templates.iter().enumerate() {
        let module = &modules[function.span.source];
        if matches!(module.role, Role::Adapter | Role::Test) && function.name.starts_with("port.") {
            names.remove(&module.qualify(&function.name));
            let name = format!("{}.{}.{}", module.component, module.domain, function.name);
            if implementations.get(&name).is_none_or(|count| *count <= 1) {
                names.insert(name, index);
            }
        }
    }
    let ports = ports::bind(
        declarations,
        modules,
        &templates,
        &mut diagnostics,
        &mut invalid,
    );
    let mut state = Expander {
        graph: Calls {
            ports: HashMap::new(),
            dispatches: HashMap::new(),
            functions: Vec::new(),
            identities: Vec::new(),
            source_names: Vec::new(),
            labels: Vec::new(),
            edges: Vec::new(),
            outgoing: Vec::new(),
            incoming: Vec::new(),
            order: Vec::new(),
            by_span: HashMap::new(),
            walks: HashSet::new(),
            by_name: HashMap::new(),
            contracts: Vec::new(),
            diagnostics,
            invalid: HashSet::new(),
            concrete: 0,
        },
        templates,
        names,
        modules,
        invalid,
        templates_for: Vec::new(),
        bindings: Vec::new(),
        cache: HashMap::new(),
        cursor: 0,
        ports,
    };
    for template in 0..state.templates.len() {
        if state.templates[template]
            .inputs
            .iter()
            .all(|f| f.kind.handler.is_none())
        {
            let index = state.instance(template, Vec::new());
            state
                .graph
                .by_name
                .insert(state.graph.source_names[index].clone(), index);
        }
    }
    // 多实现 Port 本身是静态图节点；所有候选都进入拓扑、效果与失败检查。
    for template in 0..state.templates.len() {
        let contract = state.templates[template];
        if !matches!(contract.body, ast::Body::Contract) {
            continue;
        }
        let caller = state.instance(template, Vec::new());
        let mut targets = state
            .ports
            .iter()
            .filter_map(|(&index, bound)| (bound.span == contract.span).then_some(index))
            .collect::<Vec<_>>();
        targets.sort_unstable();
        let mut variants = Vec::new();
        for target in targets {
            let target = state.instance(target, Vec::new());
            let span = state.graph.functions[target].span;
            state.edge(caller, target, span, span, false, Vec::new());
            variants.push(target);
        }
        state.graph.dispatches.insert(caller, variants);
    }
    state.resolve();
    state.graph.concrete = state.graph.functions.len();
    // 原型代表已声明的 handler 合同，不是假造实现；仅供模板检查，不进入原生程序。
    for template in 0..state.templates.len() {
        let function = state.templates[template];
        let mut bindings = Vec::new();
        for field in &function.inputs {
            let Some(handler) = &field.kind.handler else {
                continue;
            };
            let index = state.push(
                Cow::Owned(ast::Function {
                    block: false,
                    transaction: false,
                    name: field.name.clone(),
                    inputs: handler.inputs.clone(),
                    outputs: handler.outputs.clone(),
                    recover: None,
                    fails: None,
                    body: ast::Body::Contract,
                    span: field.span,
                }),
                format!(
                    "{}.handler.{}",
                    state.modules[function.span.source].qualify(&function.name),
                    field.name
                ),
                None,
                HashMap::new(),
            );
            bindings.push(index);
        }
        if !bindings.is_empty() {
            let index = state.instance(template, bindings);
            state
                .graph
                .by_name
                .insert(state.graph.source_names[index].clone(), index);
        }
    }
    state.resolve();
    let adjacency = state
        .graph
        .outgoing
        .iter()
        .map(|edges| {
            edges
                .iter()
                .map(|&edge| {
                    let call = &state.graph.edges[edge];
                    (call.target, call.span)
                })
                .collect()
        })
        .collect::<Vec<_>>();
    let (order, error) = partial_order(&adjacency, &state.graph.source_names, "recursive calls");
    state.graph.order = order;
    state.graph.diagnostics.extend(error);
    state.graph
}

fn check_templates(
    templates: &[&ast::Function],
    modules: &[Module],
    names: &mut HashMap<String, usize>,
    invalid: &mut HashSet<usize>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    for (index, function) in templates.iter().enumerate() {
        let module = &modules[function.span.source];
        let operation = if matches!(module.role, Role::Adapter | Role::Test) {
            function
                .name
                .strip_prefix("port.")
                .unwrap_or(&function.name)
        } else {
            &function.name
        };
        if let Err(error) = names::validate(operation, Style::Function, function.span) {
            diagnostics.push(error);
            invalid.insert(index);
        }
        if !(matches!(
            module.role,
            Role::App | Role::Domain | Role::Adapter | Role::Test
        ) || module.role == Role::Port && matches!(function.body, ast::Body::Contract))
        {
            diagnostics.push(Diagnostic::new(
                "C003",
                "this role does not allow function bodies",
                function.span,
            ));
            invalid.insert(index);
        }
        if matches!(function.body, ast::Body::Flow(_)) && module.role == Role::Domain {
            diagnostics.push(Diagnostic::new(
                "C003",
                "flow definitions belong in app or adapter",
                function.span,
            ));
            invalid.insert(index);
        }
        let identity = module.qualify(&function.name);
        if let Some(previous) = names.insert(identity.clone(), index) {
            let mut error = Diagnostic::new(
                "C001",
                format!("duplicate definition {identity}"),
                function.span,
            );
            error
                .related
                .push((templates[previous].span, "first definition".into()));
            diagnostics.push(error);
            invalid.extend([previous, index]);
        }
        // 静态参数擦除之前核对原声明；仅有 handler 的规则仍有一个编译期输入。
        if matches!(function.body, ast::Body::Rule(_)) && function.inputs.is_empty() {
            diagnostics.push(Diagnostic::new(
                "C009",
                "a rule requires at least one input",
                function.span,
            ));
            invalid.insert(index);
        }
        let mut parameters = HashSet::new();
        for field in function.inputs.iter().chain(&function.outputs) {
            if let Err(error) = names::validate(&field.name, Style::Value, field.span) {
                diagnostics.push(error);
                invalid.insert(index);
            }
            if !parameters.insert(&field.name) {
                diagnostics.push(Diagnostic::new(
                    "C001",
                    "input and output names must be distinct",
                    field.span,
                ));
                invalid.insert(index);
            }
            if field.kind.handler.is_some()
                && (field.kind.nullable
                    || !field.kind.arguments.is_empty()
                    || !field.kind.bounds.is_empty())
            {
                diagnostics.push(Diagnostic::new(
                    "C005",
                    "handler cannot have type arguments, nullability or value bounds",
                    field.span,
                ));
                invalid.insert(index);
            }
        }
    }
}

impl<'a> Expander<'a, '_> {
    fn push(
        &mut self,
        function: Cow<'a, ast::Function>,
        identity: String,
        template: Option<usize>,
        bindings: HashMap<String, usize>,
    ) -> usize {
        let index = self.graph.functions.len();
        self.graph.functions.push(function);
        self.graph.identities.push(identity.clone());
        self.graph.source_names.push(identity.clone());
        self.graph.labels.push(identity);
        self.graph.outgoing.push(Vec::new());
        self.graph.incoming.push(Vec::new());
        self.graph.contracts.push(Vec::new());
        self.templates_for.push(template);
        self.bindings.push(bindings);
        index
    }

    fn instance(&mut self, template: usize, targets: Vec<usize>) -> usize {
        let key = (template, targets);
        if let Some(&index) = self.cache.get(&key) {
            return index;
        }
        let source = self.templates[template];
        let static_inputs = source
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, f)| f.kind.handler.is_some())
            .map(|(i, _)| i)
            .collect::<Vec<_>>();
        let bindings = static_inputs
            .iter()
            .zip(&key.1)
            .map(|(&i, &target)| (source.inputs[i].name.clone(), target))
            .collect();
        let source_name = self.modules[source.span.source].qualify(&source.name);
        let identity = if key.1.is_empty() {
            source_name.clone()
        } else {
            let mut digest = Sha256::new();
            for target in &key.1 {
                let name = &self.graph.identities[*target];
                digest.update(name.len().to_le_bytes());
                digest.update(name.as_bytes());
            }
            format!("{source_name}__handler_{:x}", digest.finalize())
        };
        let function = if static_inputs.is_empty() {
            Cow::Borrowed(source)
        } else {
            let mut function = source.clone();
            function.inputs.retain(|f| f.kind.handler.is_none());
            if let ast::Body::Rule(rule) = &mut function.body {
                let offset = usize::from(rule.rows[0].name.is_some());
                for &position in static_inputs.iter().rev() {
                    if rule.header[position + offset].0 != source.inputs[position].name
                        || rule.rows.iter().any(|row| {
                            !matches!(
                                row.conditions[position].alternatives.as_slice(),
                                [ast::Pattern::Any]
                            )
                        })
                    {
                        self.graph.diagnostics.push(Diagnostic::new("C005", "a static handler column must use its parameter name and '-' conditions", source.inputs[position].span));
                        self.invalid.insert(template);
                    }
                    rule.header.remove(position + offset);
                    for row in &mut rule.rows {
                        row.conditions.remove(position);
                    }
                }
            }
            Cow::Owned(function)
        };
        let index = self.push(function, identity, Some(template), bindings);
        if let Some(contract) = self.ports.get(&template) {
            self.graph.ports.insert(index, *contract);
        }
        self.graph.labels[index] = if key.1.is_empty() {
            source_name.clone()
        } else {
            let labels = static_inputs
                .iter()
                .zip(&key.1)
                .map(|(&position, &target)| {
                    format!(
                        "{} = {}",
                        source.inputs[position].name, self.graph.source_names[target]
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{source_name} [{labels}]")
        };
        self.graph.source_names[index] = source_name;
        if self.invalid.contains(&template) {
            self.graph.invalid.insert(index);
        }
        self.cache.insert(key, index);
        index
    }

    fn resolve(&mut self) {
        while self.cursor < self.graph.functions.len() {
            let caller = self.cursor;
            self.cursor += 1;
            let Some(template) = self.templates_for[caller] else {
                continue;
            };
            let function = self.templates[template];
            if let Err(error) = self.body(caller, function) {
                self.graph.diagnostics.push(error);
                self.graph.invalid.insert(caller);
            }
        }
    }
}
