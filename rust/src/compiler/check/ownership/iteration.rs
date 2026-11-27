//! 跨轮次输入始终存活；只有本轮元素的最后使用可以移动，不为遍历复制整份来源。

use super::*;

impl State<'_> {
    pub(super) fn iteration(&mut self, iteration: &Loop) {
        // 跨轮次读取必须保留。只扫描循环体，避免嵌套时重复执行所有权分析。
        let mut outer = self.live.clone();
        for row in iteration.rows.iter().filter(|r| !r.takes_none()) {
            for value in row
                .value
                .iter()
                .chain(row.element.iter())
                .chain(row.filters.iter().map(|f| &f.value))
                .chain(row.sort.iter().map(|s| &s.value))
            {
                value.visit(&mut |e| {
                    if let ExpressionKind::Variable(id) = e.kind
                        && id < iteration.item
                    {
                        outer[id].get_or_insert(false);
                    }
                    true
                });
            }
        }
        self.live.clone_from(&outer);
        self.fields.clear();
        self.iteration_rows(iteration);
        let storage = self.storage(iteration.item);
        self.live = outer;
        self.fields.clear();
        for row in iteration.rows.iter().rev() {
            if let Some(fold) = &row.fold {
                self.expression(&fold.seed, true);
            }
            if let Some(limit) = &row.take {
                self.expression(limit, false);
            }
        }
        if let Some(limit) = &iteration.parallel {
            self.expression(limit, false);
        }
        match &iteration.source {
            LoopSource::Walk {
                seed,
                state,
                update,
                ..
            } => {
                self.expression(update, true);
                self.storage(*state);
                self.result.locals[*state] = Storage::Owned;
                self.expression(seed, true);
            }
            LoopSource::List(value) => {
                if let Some(map) = entry_source(value, self.program) {
                    self.expression(map, false);
                    return;
                }
                let item = &self.function.locals[iteration.item].kind;
                self.expression(
                    value,
                    storage == Storage::Owned && !copy(item, self.program),
                );
            }
            LoopSource::Range(start, end) => {
                self.expression(end, false);
                self.expression(start, false);
            }
            LoopSource::Bytes(value)
            | LoopSource::Stream(value)
            | LoopSource::SyncStream(value) => self.expression(value, false),
        }
    }

    fn iteration_rows(&mut self, iteration: &Loop) {
        for row in iteration.rows.iter().rev() {
            if row.takes_none() {
                continue;
            }
            if let Some(element) = &row.element {
                self.expression(element, true);
            }
            if let Some(value) = &row.value {
                self.expression(
                    value,
                    matches!(
                        row.aggregate,
                        Aggregate::List
                            | Aggregate::Group
                            | Aggregate::Index
                            | Aggregate::First
                            | Aggregate::Min
                            | Aggregate::Max
                            | Aggregate::Fold
                            | Aggregate::FoldUntil
                    ),
                );
            }
            if let Some(fold) = &row.fold {
                let storage = self.storage(fold.accumulator);
                if storage != Storage::Unused {
                    self.result.locals[fold.accumulator] = Storage::Owned;
                }
            }
            for key in row.sort.iter().rev() {
                self.expression(&key.value, true);
            }
            for filter in row.filters.iter().rev() {
                self.bindings(&filter.bindings, filter.present.as_slice());
                if let Some(present) = &filter.present {
                    self.present(present);
                }
                // 列头源码相同，但各行的求值是不同使用点；分开保存移动与借用决策。
                let surrounding = std::mem::take(&mut self.result.reads);
                if filter.temporary {
                    let local = filter.binding_source.unwrap();
                    self.read(local, false);
                    let mut storage = self.storage(local);
                    if storage == Storage::Borrowed && !borrowable(&filter.value) {
                        storage = Storage::Owned;
                        self.result.locals[local] = storage;
                    }
                    self.expression(&filter.value, storage == Storage::Owned);
                } else {
                    self.expression(&filter.value, false);
                }
                let reads = std::mem::replace(&mut self.result.reads, surrounding);
                self.result.filters.insert(filter.condition.span, reads);
            }
        }
    }
}
