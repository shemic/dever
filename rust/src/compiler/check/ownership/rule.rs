//! 每个分支独立计算最后使用，再合并输入需求；分支间不会相互制造复制。

use super::*;

impl State<'_> {
    pub(super) fn rules(&mut self, rows: &[RuleRow], outputs: bool) {
        let tail = self.live.clone();
        let mut inputs = tail.clone();
        for row in rows {
            self.live.clone_from(&tail);
            self.fields.clear();
            for value in row.results.iter().rev() {
                self.expression(value, outputs);
            }
            self.bindings(&row.bindings, &row.present);
            for present in &row.present {
                self.present(present);
            }
            for (input, demand) in inputs.iter_mut().zip(&self.live) {
                if let Some(owned) = demand {
                    *input = Some(*owned || input.unwrap_or(false));
                }
            }
        }
        self.live = inputs;
        self.fields.clear();
    }
    pub(super) fn bindings(&mut self, bindings: &[Binding], present: &[PresentInput]) {
        let mut by_input: HashMap<usize, Vec<(usize, Storage)>> = HashMap::new();
        for binding in bindings {
            let storage = self.storage(binding.local);
            if storage == Storage::Unused {
                continue;
            }
            by_input
                .entry(binding.input)
                .or_default()
                .push((binding.local, storage));
        }
        for (input, bindings) in by_input {
            let whole_used = self.live[input].is_some()
                || present
                    .iter()
                    .any(|present| present.input == input && self.live[present.local].is_some());
            let moves = !whole_used
                && bindings.iter().any(|(local, storage)| {
                    *storage == Storage::Owned
                        && !copy(&self.function.locals[*local].kind, self.program)
                });
            for (local, storage) in bindings {
                let access = if copy(&self.function.locals[local].kind, self.program) {
                    Access::Copy
                } else if storage == Storage::Borrowed {
                    Access::Borrow
                } else if moves {
                    Access::Move
                } else {
                    Access::Clone
                };
                self.result.projections.insert(local, access);
            }
            self.read(input, moves);
        }
    }
}
