//! 配置声明与读取位置进入同一符号索引；导航不读取实际配置内容。

use super::*;

pub(super) fn append(project: &Project, program: &Analysis, index: &mut Index) {
    let first = program.functions.len()
        + program.definitions.len()
        + program.commands.len()
        + program.jobs.len()
        + program.constants.len();
    let declarations = project
        .declarations
        .iter()
        .filter_map(crate::syntax::ast::Declaration::setting)
        .map(|field| (field.span, field))
        .collect::<HashMap<_, _>>();
    for (offset, setting) in program.settings.iter().enumerate() {
        let span = setting.field.span;
        if program.excluded_sources.contains(&span.source) {
            continue;
        }
        index.symbols.push(Symbol {
            id: first + offset,
            name: setting.name.clone(),
            source_name: setting.name.clone(),
            kind: "setting",
            declarations: vec![location(&project.sources, span)],
            signatures: vec![super::super::format::setting(
                &declarations[&span],
                &setting.name,
            )],
        });
    }
    let visible = index
        .symbols
        .iter()
        .map(|symbol| symbol.id)
        .collect::<BTreeSet<_>>();
    for (caller, function) in program
        .functions
        .iter()
        .enumerate()
        .filter_map(|(id, function)| function.as_ref().map(|f| (id, f)))
    {
        for &(setting, span) in &function.setting_references {
            let callee = first + setting;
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
