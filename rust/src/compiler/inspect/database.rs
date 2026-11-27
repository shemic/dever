//! 具名 SQL 有自己的来源与调用边，流程节点可直接导航到声明。
use super::*;
pub(super) fn append(project: &Project, program: &Analysis, index: &mut Index) {
    let first = index
        .symbols
        .iter()
        .map(|s| s.id)
        .max()
        .map_or(0, |id| id + 1);
    let mut identities = HashMap::new();
    for (record, definition) in program.definitions.iter().enumerate() {
        let Some(model) = &definition.model else {
            continue;
        };
        for (position, query) in model.sql.iter().enumerate() {
            if program.excluded_sources.contains(&query.span.source) {
                continue;
            }
            let id = first + identities.len();
            let name = project.modules[query.span.source].qualify(&query.name);
            identities.insert((record, position), id);
            let source = project
                .declarations
                .iter()
                .find(|d| d.span() == query.span)
                .unwrap();
            index.symbols.push(Symbol {
                id,
                name: name.clone(),
                source_name: name,
                kind: "sql",
                declarations: vec![location(&project.sources, query.span)],
                signatures: vec![super::super::format::definitions([source])],
            });
        }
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
                if let ExpressionKind::Builtin(
                    Builtin::Database {
                        record,
                        operation:
                            DatabaseOp::Sql {
                                index: position, ..
                            },
                        ..
                    },
                    _,
                ) = &value.kind
                    && let Some(&callee) = identities.get(&(*record, *position))
                {
                    index.calls.push(Edge {
                        caller,
                        callee,
                        kind: "sql",
                        site: location(&project.sources, value.span),
                    });
                }
                true
            });
        }
    }
}
