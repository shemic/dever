//! 每个实现独立满足完整 Port；单实现直连，多实现交给已检查的选择节点。
use super::*;

pub(super) fn bind<'a>(
    declarations: &'a [ast::Declaration],
    modules: &[Module],
    templates: &[&ast::Function],
    diagnostics: &mut Vec<Diagnostic>,
    invalid: &mut HashSet<usize>,
) -> HashMap<usize, &'a ast::Function> {
    let mut contracts = HashMap::new();
    for declaration in declarations {
        let ast::Declaration::Function(function) = declaration else {
            continue;
        };
        if !matches!(function.body, ast::Body::Contract) {
            continue;
        }
        let module = &modules[function.span.source];
        if module.role != Role::Port || function.recover.is_some() {
            diagnostics.push(Diagnostic::new(
                "C003",
                "bodyless signatures belong in port files and cannot recover",
                function.span,
            ));
            continue;
        }
        if let Err(error) = names::validate(&function.name, Style::Function, function.span) {
            diagnostics.push(error);
        }
        if function
            .inputs
            .iter()
            .chain(&function.outputs)
            .any(|field| field.kind.handler.is_some())
        {
            diagnostics.push(Diagnostic::new(
                "C005",
                "Port signatures cannot accept static handlers",
                function.span,
            ));
        }
        let name = module.qualify(&function.name);
        if contracts.insert(name, function).is_some() {
            diagnostics.push(Diagnostic::new(
                "C001",
                "duplicate Port operation",
                function.span,
            ));
        }
    }
    let mut bound = HashMap::new();
    let mut implemented = HashSet::new();
    for (index, function) in templates.iter().enumerate() {
        let module = &modules[function.span.source];
        if function.fails.is_some() && !matches!(function.body, ast::Body::Contract) {
            diagnostics.push(Diagnostic::new(
                "C005",
                "fails belongs on the Port contract; implementations infer failures",
                function.span,
            ));
            invalid.insert(index);
        }
        if !matches!(module.role, Role::Adapter | Role::Test) || !function.name.starts_with("port.")
        {
            continue;
        }
        let name = format!("{}.{}.{}", module.component, module.domain, function.name);
        match contracts.get(&name) {
            Some(contract) => {
                bound.insert(index, *contract);
                implemented.insert(name);
            }
            None => {
                diagnostics.push(Diagnostic::new(
                    "C004",
                    "Adapter operation has no Port declaration",
                    function.span,
                ));
                invalid.insert(index);
            }
        }
    }
    let active_sources = declarations
        .iter()
        .map(|d| d.span().source)
        .collect::<HashSet<_>>();
    for (_source, module) in modules
        .iter()
        .enumerate()
        .filter(|(i, m)| m.role == Role::Adapter && active_sources.contains(i))
    {
        for (name, contract) in &contracts {
            if !module.same_domain(&modules[contract.span.source]) {
                continue;
            }
            if !templates.iter().any(|f| {
                modules[f.span.source].identity() == module.identity()
                    && format!("{}.{}.{}", module.component, module.domain, f.name) == *name
            }) {
                diagnostics.push(Diagnostic::new(
                    "C004",
                    format!(
                        "Port operation requires an Adapter implementation in {}",
                        module.identity()
                    ),
                    contract.span,
                ));
            }
        }
    }
    for (name, contract) in contracts {
        if !implemented.contains(&name) {
            diagnostics.push(Diagnostic::new(
                "C004",
                "Port operation requires an Adapter implementation",
                contract.span,
            ));
        }
    }
    bound
}
