//! 累积状态用有限结构归纳：初值和每次更新都进入不动点，不展开运行次数。

use super::*;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Reachable {
    own: bool,
    guaranteed: bool,
    fields: BTreeMap<usize, Reachable>,
    variants: BTreeMap<usize, Reachable>,
    element: Option<Box<Reachable>>,
}

impl Reachable {
    pub(super) fn of(value: &ErrorValue) -> Self {
        let mut nested = value
            .fields
            .values()
            .chain(value.variants.values())
            .flat_map(|value| value.tokens.iter().copied())
            .collect::<BTreeSet<_>>();
        let element = value.sequence.as_ref().map(|sequence| {
            let values: Vec<_> = match sequence {
                ErrorSequence::Known(values) => values.iter().collect(),
                ErrorSequence::Unknown(value) => vec![value.as_ref()],
            };
            let mut joined = None;
            for value in values {
                nested.extend(&value.tokens);
                let shape = Self::of(value);
                if let Some(previous) = &mut joined {
                    Self::join(previous, &shape);
                } else {
                    joined = Some(shape);
                }
            }
            Box::new(joined.unwrap_or_default())
        });
        Self {
            own: !value.tokens.is_subset(&nested),
            guaranteed: value.guaranteed,
            fields: value
                .fields
                .iter()
                .map(|(index, value)| (*index, Self::of(value)))
                .collect(),
            variants: value
                .variants
                .iter()
                .map(|(index, value)| (*index, Self::of(value)))
                .collect(),
            element,
        }
    }

    pub(super) fn join(&mut self, other: &Self) {
        self.own |= other.own;
        self.guaranteed &= other.guaranteed;
        for (index, value) in &other.fields {
            self.fields.entry(*index).or_default().join(value);
        }
        for (index, value) in &other.variants {
            if let Some(previous) = self.variants.get_mut(index) {
                previous.join(value);
            } else {
                self.variants.insert(*index, value.clone());
            }
        }
        if let Some(value) = &other.element {
            if let Some(previous) = &mut self.element {
                previous.join(value);
            } else {
                self.element = Some(value.clone());
            }
        }
    }
}

impl State<'_> {
    pub(super) fn reachable(
        &mut self,
        shape: &Reachable,
        depth: usize,
    ) -> Result<ErrorValue, Diagnostic> {
        self.budget(depth)?;
        let mut value = ErrorValue {
            guaranteed: shape.guaranteed,
            ..ErrorValue::default()
        };
        if shape.own {
            value.tokens.insert(self.token());
        }
        for (index, field) in &shape.fields {
            let field = self.reachable(field, depth + 1)?;
            value.tokens.extend(&field.tokens);
            value.fields.insert(*index, field);
        }
        for (index, variant) in &shape.variants {
            let variant = self.reachable(variant, depth + 1)?;
            value.tokens.extend(&variant.tokens);
            value.variants.insert(*index, variant);
        }
        if let Some(element) = &shape.element {
            let element = self.reachable(element, depth + 1)?;
            value.tokens.extend(&element.tokens);
            value.sequence = Some(ErrorSequence::Unknown(Box::new(element)));
        }
        Ok(value)
    }

    pub(super) fn fold(
        &mut self,
        row: &LoopRow,
        seed: &ErrorValue,
    ) -> Result<ErrorValue, Diagnostic> {
        let fold = row.fold.as_ref().expect("checked fold");
        let mut invariant = Reachable::of(seed);
        let identity = loop {
            let mut probe = self.clone();
            let input = probe.reachable(&invariant, 0)?;
            probe.values[fold.accumulator] = input.clone();
            let updated = probe.fold_update(row)?;
            let input = probe.normalize(input)?;
            probe.pending = probe.expand(&probe.pending.clone())?;
            // 每个可能到达的位置独立带义务；不能用本轮新错误的别名代替上一轮。
            if !probe.terminated
                && !updated.guaranteed
                && !input
                    .tokens
                    .intersection(&probe.pending)
                    .all(|token| updated.tokens.contains(token))
            {
                return Err(Diagnostic::new(
                    "C012",
                    "fold update may discard an earlier accumulator failure",
                    row.span,
                ));
            }
            self.work = probe.work;
            let mut next = invariant.clone();
            if !probe.terminated {
                next.join(&Reachable::of(&updated));
            }
            if next == invariant {
                break input == updated;
            }
            invariant = next;
        };
        let mut initial = self.clone();
        initial.values[fold.accumulator] = seed.clone();
        initial.pending.extend(&seed.tokens);
        let first = initial.fold_update(row)?;
        let identity = identity && first == initial.normalize(seed.clone())?;
        self.work = initial.work;
        let input = self.reachable(&invariant, 0)?;
        self.values[fold.accumulator] = input.clone();
        let updated = self.fold_update(row)?;
        let expanded = self.normalize(input.clone())?;
        self.pending = self.expand(&self.pending.clone())?;
        self.pending
            .retain(|token| !expanded.tokens.contains(token) && !updated.tokens.contains(token));
        if identity || self.terminated {
            self.normalize(seed.clone())
        } else {
            self.fold_origins(&input, &updated, seed)
        }
    }

    fn fold_origins(
        &mut self,
        input: &ErrorValue,
        updated: &ErrorValue,
        seed: &ErrorValue,
    ) -> Result<ErrorValue, Diagnostic> {
        let seed = self.normalize(seed.clone())?;
        let mut initial = BTreeMap::new();
        let mut transfer = BTreeMap::new();
        let mut owners = BTreeMap::new();
        // 每个状态位置只有一个原型身份；用现有字段绑定取得初值和更新的来源。
        self.bind(input, &seed, &mut initial, &BTreeMap::new())?;
        self.bind(input, updated, &mut transfer, &BTreeMap::new())?;
        for token in &input.tokens {
            for leaf in self.expand(&[*token].into())? {
                owners.insert(leaf, *token);
            }
        }
        let mut origins = initial.clone();
        loop {
            let mut next = initial.clone();
            for (position, values) in &transfer {
                for token in values {
                    self.budget(0)?;
                    let sources = if let Some(owner) = owners.get(token) {
                        origins[owner].clone()
                    } else {
                        [*token].into()
                    };
                    next.get_mut(position).unwrap().extend(sources);
                }
            }
            if origins == next {
                break;
            }
            origins = next;
        }
        let mut mapping = BTreeMap::new();
        let mut aliases: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
        for (position, sources) in origins {
            let mut tokens = BTreeSet::new();
            for source in sources {
                self.budget(0)?;
                let token = self.token();
                tokens.insert(token);
                // 初值总会进入结果或被更新明确处理；保留其别名。每轮新错误仍独立，
                // 不让短路结果或空遍历冒充处理了来源/捕获参数中的全部错误。
                if seed.tokens.contains(&source) {
                    aliases.entry(source).or_default().insert(token);
                }
            }
            mapping.insert(position, tokens);
        }
        self.splits.extend(aliases);
        self.instantiate(input, &mut mapping, 0)
    }

    fn fold_update(&mut self, row: &LoopRow) -> Result<ErrorValue, Diagnostic> {
        let mut value = self.expression(row.value.as_ref().expect("fold update"))?;
        if row.aggregate == Aggregate::FoldUntil && !self.terminated {
            value = value.fields.remove(&0).expect("checked acc output");
        }
        Ok(value)
    }
}
