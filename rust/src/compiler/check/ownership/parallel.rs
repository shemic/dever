//! 并发参数在启动前求值；借用持续到整组退出，独立字段仍可分别移动。
use super::*;
type Held = HashMap<usize, Option<HashSet<usize>>>;

impl State<'_> {
    fn hold(&mut self, value: &Expression, held: &mut Held) {
        if holder(value, self.program) {
            self.result.temporaries.insert(std::ptr::from_ref(value));
        } else {
            borrow(value, held);
        }
    }

    pub(super) fn parallel(&mut self, statements: &[Statement]) {
        let mut held = Held::new();
        for statement in statements {
            let value = statement.value().operation();
            match &value.kind {
                ExpressionKind::Call(target, arguments) => {
                    let parameters = &self.callees[*target].as_ref().unwrap().parameters;
                    for (argument, storage) in arguments.iter().zip(parameters) {
                        if *storage == Storage::Borrowed {
                            self.hold(argument, &mut held);
                        }
                    }
                }
                ExpressionKind::Builtin(operation, arguments) => {
                    for (index, argument) in arguments.iter().enumerate() {
                        if !operation.owns(index) {
                            self.hold(argument, &mut held);
                        }
                    }
                }
                _ => {}
            }
        }
        // 纯表达式的自由值也在启动前捕获；先确定读取方式，再延长实际借用。
        let live = self.live.clone();
        let fields = self.fields.clone();
        for statement in statements.iter().rev() {
            self.statement(statement);
        }
        for statement in statements {
            let value = statement.value().operation();
            if matches!(
                value.kind,
                ExpressionKind::Call(..) | ExpressionKind::Builtin(..)
            ) {
                continue;
            }
            value.visit(&mut |value| match &value.kind {
                ExpressionKind::Field(base, _)
                    if matches!(base.kind, ExpressionKind::Variable(_)) =>
                {
                    if self.result.reads[&value.span] == Access::Borrow {
                        borrow(value, &mut held);
                    }
                    false
                }
                ExpressionKind::Variable(_) => {
                    if self.result.reads[&value.span] == Access::Borrow {
                        borrow(value, &mut held);
                    }
                    false
                }
                _ => true,
            });
        }
        self.live = live;
        self.fields = fields;
        for statement in statements.iter().rev() {
            for (&local, fields) in &held {
                if self.live[local].is_none() {
                    if let Some(fields) = fields {
                        self.fields.insert(local, fields.clone());
                    }
                } else if let (Some(current), Some(fields)) = (self.fields.get_mut(&local), fields)
                {
                    current.extend(fields);
                }
                if fields.is_none() {
                    self.fields.remove(&local);
                }
                self.live[local].get_or_insert(false);
                if let Some(owner) = self.origins[local] {
                    self.live[owner].get_or_insert(false);
                    self.fields.remove(&owner);
                }
            }
            self.statement(statement);
        }
    }
}

fn borrow(value: &Expression, held: &mut Held) {
    use ExpressionKind::*;
    match &value.kind {
        Variable(local) => {
            held.insert(*local, None);
        }
        Field(base, field) => {
            if let Variable(local) = base.kind {
                if let std::option::Option::Some(fields) = held
                    .entry(local)
                    .or_insert_with(|| std::option::Option::Some(HashSet::new()))
                {
                    fields.insert(*field);
                }
            } else {
                borrow(base, held);
            }
        }
        Some(value) => borrow(value, held),
        Builtin(super::Builtin::Get, arguments) => borrow(&arguments[0], held),
        _ => {}
    }
}

fn holder(value: &Expression, program: &Program) -> bool {
    if let ExpressionKind::Some(inner) = &value.kind {
        return holder(inner, program);
    }
    !copy(&value.value_type, program)
        && !borrowable(value)
        && !matches!(value.kind, ExpressionKind::Text(_) | ExpressionKind::Null)
}
