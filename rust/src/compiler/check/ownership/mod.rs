//! 按调用依赖顺序分析参数，再按实际控制结构逆序确定值的最后使用。

mod expression;
mod iteration;
mod loans;
mod parallel;
mod rule;

use crate::compiler::model::*;
use std::collections::{HashMap, HashSet};

pub fn analyze(program: &Program) -> Vec<Ownership> {
    let mut decisions = (0..program.functions.len())
        .map(|_| None)
        .collect::<Vec<_>>();
    for &index in &program.order {
        let function = &program.functions[index];
        let mut state = State {
            program,
            function,
            callees: &decisions,
            live: vec![None; function.locals.len()],
            fields: HashMap::new(),
            origins: vec![None; function.locals.len()],
            settings: loans::settings(function),
            fixed_storage: false,
            result: Ownership {
                temporaries: HashSet::new(),
                parameters: Vec::new(),
                locals: vec![Storage::Unused; function.locals.len()],
                reads: HashMap::new(),
                filters: HashMap::new(),
                projections: HashMap::new(),
                outputs: Vec::new(),
            },
        };
        state.body();
        // 先确定局部值是否持有数据，再把借用别名的使用期传回所有者。
        // 两遍有界分析；第二遍不改变存储形态，也不在生成阶段补 clone。
        state.origins = loans::origins(function, &state.result);
        state.fixed_storage = true;
        state.live.fill(None);
        state.fields.clear();
        state.result.outputs.clear();
        state.body();
        for (index, field) in function.signature.inputs.iter().enumerate() {
            let storage = if field
                .input_contract()
                .is_some_and(|c| c.text != TextMode::Raw)
                || copy(&field.kind, program)
                || state.live[index] == Some(true)
            {
                Storage::Owned
            } else {
                Storage::Borrowed
            };
            state.result.parameters.push(storage);
            state.result.locals[index] = storage;
        }
        decisions[index] = Some(state.result);
    }
    decisions
        .into_iter()
        .map(|decision| decision.expect("checked dependency order"))
        .collect()
}

impl State<'_> {
    fn body(&mut self) {
        match &self.function.body {
            Body::Contract => unreachable!("handler contracts are not emitted"),
            Body::Statements {
                statements,
                outputs,
                flow,
            } => {
                for local in outputs.iter().rev() {
                    let access = self.read(*local, true);
                    self.result.outputs.push(access);
                }
                self.result.outputs.reverse();
                let mut end = statements.len();
                while end > 0 {
                    let mut start = end - 1;
                    if let Some(steps) = flow
                        && let Some(group) = &steps[start].parallel
                    {
                        while start > 0 && steps[start - 1].parallel.as_ref() == Some(group) {
                            start -= 1;
                        }
                    }
                    if end - start > 1 {
                        self.parallel(&statements[start..end]);
                    } else {
                        self.statement(&statements[start]);
                    }
                    end = start;
                }
            }
            Body::Dispatch(dispatch) => {
                let mut inputs = vec![None; self.function.locals.len()];
                for variant in &dispatch.variants {
                    self.live.fill(None);
                    self.fields.clear();
                    self.expression(&variant.call, true);
                    for (input, demand) in inputs.iter_mut().zip(&self.live) {
                        if let Some(owned) = demand {
                            *input = Some(*owned || input.unwrap_or(false));
                        }
                    }
                }
                self.live = inputs;
                self.fields.clear();
            }
            Body::Rule(rows) => self.rules(rows, !self.function.signature.outputs.is_empty()),
            Body::Loop(iteration) => self.iteration(iteration),
        }
    }
}

/// 直接遍历 Copy 条目时借用 Map，不先复制 Map 再物化条目列表。
pub fn entry_source<'a>(value: &'a Expression, program: &Program) -> Option<&'a Expression> {
    if let ExpressionKind::Builtin(Builtin::Entries, values) = &value.kind
        && let Type::List(item) = &value.value_type
        && copy(item, program)
    {
        Some(&values[0])
    } else {
        None
    }
}

pub fn copy(kind: &Type, program: &Program) -> bool {
    match kind {
        Type::Unit
        | Type::Never
        | Type::Null
        | Type::ApiError
        | Type::Bool
        | Type::Int
        | Type::Float
        | Type::Decimal
        | Type::Uuid
        | Type::ModelId(_)
        | Type::DateTime
        | Type::Date
        | Type::Time
        | Type::Duration => true,
        Type::Optional(inner) => copy(inner, program),
        Type::MapEntry(key, value) => copy(key, program) && copy(value, program),
        Type::Named(index) => {
            matches!(&program.definitions[*index].shape, Shape::Choice(variants) if variants.iter().all(|variant| variant.fields.is_empty()))
        }
        Type::Outputs(index) => program.functions[*index]
            .signature
            .outputs
            .iter()
            .all(|field| copy(&field.kind, program)),
        Type::Task(_)
        | Type::Upload
        | Type::File
        | Type::Socket
        | Type::Listener
        | Type::ClientTls
        | Type::ServerTls
        | Type::HttpClient
        | Type::HttpReply
        | Type::WebSocket
        | Type::Channel(_)
        | Type::AsyncStream(_)
        | Type::Stream(_)
        | Type::Group(_)
        | Type::Text
        | Type::Id
        | Type::Bytes
        | Type::Json
        | Type::Secret
        | Type::List(_)
        | Type::Map(_, _) => false,
    }
}

struct State<'a> {
    program: &'a Program,
    function: &'a Function,
    callees: &'a [Option<Ownership>],
    live: Vec<Option<bool>>,
    /// 有活跃读取但不在此表中，表示整个值仍被使用；表内只保留实际读取的字段。
    fields: HashMap<usize, HashSet<usize>>,
    origins: Vec<Option<usize>>,
    settings: HashSet<usize>,
    fixed_storage: bool,
    result: Ownership,
}

impl State<'_> {
    fn read(&mut self, local: usize, owned: bool) -> Access {
        self.fields.remove(&local);
        let access = if copy(&self.function.locals[local].kind, self.program) {
            Access::Copy
        } else if !owned {
            Access::Borrow
        } else if self.live[local].is_some() || self.settings.contains(&local) {
            Access::Clone
        } else {
            Access::Move
        };
        self.live[local] = Some(owned || self.live[local].unwrap_or(false));
        if let Some(owner) = self.origins[local] {
            self.live[owner].get_or_insert(false);
            self.fields.remove(&owner);
        }
        access
    }

    fn storage(&mut self, local: usize) -> Storage {
        self.fields.remove(&local);
        if self.fixed_storage {
            self.live[local] = None;
            return self.result.locals[local];
        }
        let storage = match self.live[local].take() {
            None => Storage::Unused,
            Some(_)
                if self.settings.contains(&local)
                    && !copy(&self.function.locals[local].kind, self.program) =>
            {
                Storage::Borrowed
            }
            Some(owned) if owned || copy(&self.function.locals[local].kind, self.program) => {
                Storage::Owned
            }
            Some(_) => Storage::Borrowed,
        };
        self.result.locals[local] = storage;
        storage
    }

    fn present(&mut self, present: &PresentInput) {
        let storage = self.storage(present.local);
        if storage == Storage::Unused {
            return;
        }
        let access = if copy(&self.function.locals[present.local].kind, self.program) {
            Access::Copy
        } else if storage == Storage::Borrowed {
            Access::Borrow
        } else if self.live[present.input].is_some() {
            Access::Clone
        } else {
            Access::Move
        };
        self.result.projections.insert(present.local, access);
        self.read(present.input, access == Access::Move);
    }

    fn merge_live(&mut self, other: &[Option<bool>]) {
        for (live, other) in self.live.iter_mut().zip(other) {
            if let Some(other) = other {
                *live = Some(*other || live.unwrap_or(false));
            }
        }
    }

    fn error_branch(&mut self, error: &Expression) {
        let success = std::mem::replace(&mut self.live, vec![None; self.function.locals.len()]);
        let success_fields = std::mem::take(&mut self.fields);
        self.expression(error, true);
        for (local, fields) in &success_fields {
            if self.live[*local].is_none() {
                self.fields.insert(*local, fields.clone());
            } else if let Some(current) = self.fields.get_mut(local) {
                current.extend(fields);
            }
        }
        self.fields
            .retain(|local, _| success[*local].is_none() || success_fields.contains_key(local));
        self.merge_live(&success);
    }

    fn statement(&mut self, statement: &Statement) {
        match statement {
            Statement::Assign { local, value } => {
                let mut storage = self.storage(*local);
                // 新构造值由局部变量持有；只有已有值及其字段才借用，避免引用临时结果。
                if storage == Storage::Borrowed && !borrowable(value) {
                    storage = Storage::Owned;
                    self.result.locals[*local] = storage;
                }
                self.expression(value, storage == Storage::Owned);
            }
            Statement::Action(value) => self.expression(value, false),
            Statement::Check { condition, error } => {
                self.error_branch(error);
                self.expression(condition, false);
            }
            Statement::NonNull {
                local,
                value,
                error,
            } => {
                let storage = self.storage(*local);
                let ExpressionKind::Variable(original) = value.kind else {
                    unreachable!()
                };
                let access = if copy(&self.function.locals[*local].kind, self.program) {
                    Access::Copy
                } else if storage != Storage::Owned {
                    Access::Borrow
                } else if self.live[original].is_some() {
                    Access::Clone
                } else {
                    Access::Move
                };
                self.result.projections.insert(*local, access);
                self.expression(value, access == Access::Move);
                self.error_branch(error);
            }
        }
    }
}

pub(crate) fn borrowable(value: &Expression) -> bool {
    match &value.kind {
        ExpressionKind::Variable(_) | ExpressionKind::Setting(_) => true,
        ExpressionKind::Field(base, _) | ExpressionKind::Some(base) => borrowable(base),
        ExpressionKind::Builtin(Builtin::Get, arguments) => borrowable(&arguments[0]),
        _ => false,
    }
}
