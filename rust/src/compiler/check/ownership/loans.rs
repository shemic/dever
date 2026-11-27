//! SSA 别名只指向先前的值，按定义顺序一次折叠到真正持有数据的局部值。

use super::*;

pub(super) fn origins(function: &Function, ownership: &Ownership) -> Vec<Option<usize>> {
    let mut origins = vec![None; function.locals.len()];
    let mut bind = |local: usize, source: usize| {
        if ownership.locals[local] == Storage::Borrowed {
            origins[local] = Some(origins[source].unwrap_or(source));
        }
    };
    match &function.body {
        Body::Contract => unreachable!("handler contracts are not emitted"),
        Body::Dispatch(_) => {}
        Body::Loop(iteration) => {
            for filter in iteration.rows.iter().flat_map(|row| &row.filters) {
                if filter.temporary
                    && let Some(source) = base(&filter.value)
                {
                    bind(filter.binding_source.unwrap(), source);
                }
                let moved = filter.bindings.iter().any(|binding| {
                    ownership.projections.get(&binding.local) == Some(&Access::Move)
                });
                if !moved {
                    for binding in &filter.bindings {
                        bind(binding.local, binding.input);
                    }
                }
                if let Some(present) = &filter.present {
                    bind(present.local, present.input);
                }
            }
        }
        Body::Statements { statements, .. } => {
            for statement in statements {
                match statement {
                    Statement::Assign { local, value }
                    | Statement::NonNull { local, value, .. } => {
                        if let Some(source) = base(value) {
                            bind(*local, source);
                        }
                    }
                    _ => {}
                }
            }
        }
        Body::Rule(rows) => {
            for row in rows {
                let moved_inputs = row
                    .bindings
                    .iter()
                    .filter(|binding| {
                        ownership.projections.get(&binding.local) == Some(&Access::Move)
                    })
                    .map(|binding| binding.input)
                    .collect::<std::collections::HashSet<_>>();
                for binding in &row.bindings {
                    // 同次解构可以分别移动字段和借用剩余字段，不需复制整个 choice。
                    if !moved_inputs.contains(&binding.input) {
                        bind(binding.local, binding.input);
                    }
                }
                for present in &row.present {
                    bind(present.local, present.input);
                }
            }
        }
    }
    origins
}

fn base(value: &Expression) -> Option<usize> {
    match &value.kind {
        ExpressionKind::Variable(local) => Some(*local),
        ExpressionKind::Field(value, _) | ExpressionKind::Some(value) => base(value),
        // 查询结果借用集合中的元素；元素的最后读取也延长集合所有者的使用期。
        ExpressionKind::Builtin(Builtin::Get, arguments) => base(&arguments[0]),
        _ => None,
    }
}

/// 启动配置在整个调用期间存活；局部别名可一直借用，只在真正需要拥有的读取处复制。
pub(super) fn settings(function: &Function) -> HashSet<usize> {
    let mut locals = HashSet::new();
    if let Body::Statements { statements, .. } = &function.body {
        for statement in statements {
            if let Statement::Assign { local, value } | Statement::NonNull { local, value, .. } =
                statement
                && setting_value(value, &locals)
            {
                locals.insert(*local);
            }
        }
    }
    locals
}

pub(super) fn setting_value(value: &Expression, locals: &HashSet<usize>) -> bool {
    match &value.kind {
        ExpressionKind::Setting(_) => true,
        ExpressionKind::Variable(local) => locals.contains(local),
        ExpressionKind::Field(base, _) | ExpressionKind::Some(base) => setting_value(base, locals),
        ExpressionKind::Builtin(Builtin::Get, arguments) => setting_value(&arguments[0], locals),
        _ => false,
    }
}
