//! 单次元素摘要证明整遍处理；短路输出不能替尚未消费的元素解除错误义务。

use super::*;

impl State<'_> {
    pub(super) fn iteration(
        &mut self,
        iteration: &Loop,
        outputs: usize,
    ) -> Result<ErrorValue, Diagnostic> {
        let source = match &iteration.source {
            LoopSource::Walk {
                seed,
                state,
                update,
                ..
            } => self.walk(seed, *state, update, &iteration.rows)?,
            LoopSource::List(value) | LoopSource::Bytes(value) | LoopSource::Stream(value) => {
                self.expression(value)?
            }
            LoopSource::SyncStream(value) => {
                self.expression(value)?;
                // 文件流的错误在拉取时才产生；关闭或 take=0 不制造未来的读取错误。
                if self.terminated || iteration.rows.iter().all(LoopRow::takes_none) {
                    ErrorValue::default()
                } else {
                    let Type::Stream(item) = &value.value_type else {
                        unreachable!("checked synchronous stream")
                    };
                    ErrorValue::sequence(ErrorSequence::Unknown(Box::new(self.unknown(item, 0)?)))
                }
            }
            LoopSource::Range(start, end) => {
                self.expression(start)?;
                self.expression(end)?;
                ErrorValue::default()
            }
        };
        if self.terminated {
            return Ok(ErrorValue::default());
        }
        if let Some(limit) = &iteration.parallel {
            self.expression(limit)?;
        }
        let element = source
            .sequence
            .as_ref()
            .map(ErrorSequence::element)
            .unwrap_or_default();
        self.values[iteration.item] = element.clone();
        let mut seeds = Vec::new();
        for row in &iteration.rows {
            if let Some(limit) = &row.take {
                self.expression(limit)?;
            }
            let seed = row
                .fold
                .as_ref()
                .map(|fold| self.expression(&fold.seed))
                .transpose()?;
            if self.terminated {
                return Ok(ErrorValue::default());
            }
            if let Some(seed) = &seed {
                self.pending = self.expand(&self.pending.clone())?;
                // 初值转交累积状态；空遍历仍直接返回它，非空路径由归纳检查接管。
                self.pending.retain(|token| !seed.tokens.contains(token));
            }
            seeds.push(seed);
        }
        let mut entry = self.pending.clone();
        let mut handled = BTreeSet::new();
        let mut values = vec![ErrorValue::default(); outputs];
        let empty =
            matches!(&source.sequence, Some(ErrorSequence::Known(items)) if items.is_empty());
        let terminated = self.terminated;
        for (row_index, row) in iteration.rows.iter().enumerate() {
            self.values[iteration.item] = element.clone();
            if empty || row.takes_none() {
                if let Some(seed) = &seeds[row_index] {
                    values[row.output.unwrap()] = seed.clone();
                }
                if matches!(
                    row.aggregate,
                    Aggregate::List | Aggregate::Group | Aggregate::Index
                ) {
                    values[row.output.unwrap()] =
                        ErrorValue::sequence(ErrorSequence::Known(Vec::new()));
                }
                continue;
            }
            self.pending.extend(&entry);
            self.terminated = false;
            self.iteration_filters(iteration.item, &row.filters)?;
            for key in &row.sort {
                self.expression(&key.value)?;
            }
            let value = if let Some(seed) = &seeds[row_index] {
                self.fold(row, seed)?
            } else {
                row.value
                    .as_ref()
                    .map(|value| self.expression(value))
                    .transpose()?
                    .unwrap_or_default()
            };
            let value = if let Some(element) = &row.element {
                let element = self.expression(element)?;
                let element = if row.aggregate == Aggregate::Group {
                    ErrorValue::sequence(ErrorSequence::Unknown(Box::new(element)))
                } else {
                    element
                };
                ErrorValue::fields([(0, value), (1, element)])
            } else {
                value
            };
            let all_selected = row.filters.iter().all(|filter| matches!(filter.value.kind, ExpressionKind::Variable(local) if local == iteration.item));
            entry = self.expand(&entry)?;
            handled = self.expand(&handled)?;
            self.pending = self.expand(&self.pending.clone())?;
            let selected = self.expand(&self.values[iteration.item].tokens.clone())?;
            let complete = (!row.short_circuit()
                || (iteration.rows.len() == 1
                    && matches!(
                        iteration.source,
                        LoopSource::Walk { .. } | LoopSource::SyncStream(_)
                    ))
                || row
                    .value
                    .as_ref()
                    .is_some_and(|value| value.value_type == Type::Never))
                && all_selected;
            if complete {
                if self.terminated {
                    handled.extend(&selected);
                } else {
                    handled.extend(selected.difference(&self.pending).copied());
                }
            }
            let value = match row.aggregate {
                Aggregate::Fold | Aggregate::FoldUntil => value,
                Aggregate::List | Aggregate::Group | Aggregate::Index | Aggregate::First => {
                    // 原输入中的非元素值在空遍历时仍未处理。短路还可能留有其余元素。
                    // 只给可能漏掉的输入义务重新编号，新生成的失败仍保留原身份。
                    let partial = entry
                        .iter()
                        .filter(|token| !complete || !selected.contains(token));
                    let mut mapping = value
                        .tokens
                        .iter()
                        .map(|token| (*token, [*token].into()))
                        .collect::<BTreeMap<_, BTreeSet<_>>>();
                    for token in partial {
                        if value.tokens.contains(token) {
                            mapping.insert(*token, [self.token()].into());
                        }
                    }
                    let value = self.instantiate(&value, &mut mapping, 0)?;
                    if matches!(
                        row.aggregate,
                        Aggregate::List | Aggregate::Group | Aggregate::Index
                    ) {
                        ErrorValue::sequence(ErrorSequence::Unknown(Box::new(value)))
                    } else {
                        ErrorValue::variants([(0, ErrorValue::default()), (1, value)])
                    }
                }
                _ => ErrorValue::default(),
            };
            if let Some(output) = row.output {
                values[output] = value;
            }
        }
        // 遍历可能为空；只有整遍完成的元素处理可以消去来源集合的义务。
        self.pending.extend(entry.difference(&handled).copied());
        self.pending.retain(|token| !handled.contains(token));
        self.terminated = terminated;
        Ok(output(values))
    }

    fn iteration_filters(&mut self, item: usize, filters: &[LoopFilter]) -> Result<(), Diagnostic> {
        for filter in filters {
            if matches!(filter.value.kind, ExpressionKind::Variable(local) if local == item) {
                self.values[item] = narrow(
                    self.values[item].clone(),
                    &filter.value.value_type,
                    filter.fact.as_ref().expect("checked variable filter"),
                );
            }
            let value = self.expression(&filter.value)?;
            let value = if matches!(filter.value.value_type, Type::Optional(_)) {
                value.variants.get(&1).cloned().unwrap_or_default()
            } else {
                value
            };
            for binding in &filter.bindings {
                let mut bound = ErrorValue::default();
                for pattern in &filter.condition.alternatives {
                    let Pattern::Variant(index, _) = pattern else {
                        unreachable!("checked payload condition")
                    };
                    if let Some(field) = value
                        .variants
                        .get(index)
                        .and_then(|variant| variant.fields.get(&binding.field))
                    {
                        bound.merge(field);
                    }
                }
                self.values[binding.local] = bound;
            }
            if let Some(present) = &filter.present {
                self.values[present.local] = self.values[present.input]
                    .variants
                    .get(&1)
                    .cloned()
                    .unwrap_or_default();
            }
        }
        Ok(())
    }
}
