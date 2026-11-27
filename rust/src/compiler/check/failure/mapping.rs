//! 调用摘要保留互斥分支的身份；原值和别名仍覆盖拆分后的全部路径。

use super::*;

impl State<'_> {
    pub(super) fn expand(
        &mut self,
        tokens: &BTreeSet<usize>,
    ) -> Result<BTreeSet<usize>, Diagnostic> {
        let mut pending = tokens.iter().copied().collect::<Vec<_>>();
        let mut leaves = BTreeSet::new();
        while let Some(token) = pending.pop() {
            self.budget(0)?;
            if let Some(children) = self.splits.get(&token) {
                pending.extend(children);
            } else {
                leaves.insert(token);
            }
        }
        Ok(leaves)
    }

    pub(super) fn normalize(&mut self, mut value: ErrorValue) -> Result<ErrorValue, Diagnostic> {
        if self.splits.is_empty() {
            return Ok(value);
        }
        value.tokens = self.expand(&value.tokens)?;
        for field in value.fields.values_mut().chain(value.variants.values_mut()) {
            *field = self.normalize(std::mem::take(field))?;
        }
        match &mut value.sequence {
            Some(ErrorSequence::Known(values)) => {
                for value in values {
                    *value = self.normalize(std::mem::take(value))?;
                }
            }
            Some(ErrorSequence::Unknown(value)) => {
                **value = self.normalize(std::mem::take(value))?;
            }
            None => {}
        }
        Ok(value)
    }

    pub(super) fn bind(
        &mut self,
        template: &ErrorValue,
        actual: &ErrorValue,
        mapping: &mut BTreeMap<usize, BTreeSet<usize>>,
        positions: &BTreeMap<usize, Vec<usize>>,
    ) -> Result<(), Diagnostic> {
        self.budget(0)?;
        for token in &template.tokens {
            mapping.entry(*token).or_default();
        }
        let mut nested = template
            .fields
            .values()
            .chain(template.variants.values())
            .flat_map(|value| value.tokens.iter().copied())
            .collect::<BTreeSet<_>>();
        if let Some(sequence) = &template.sequence {
            nested.extend(sequence.element().tokens);
        }
        let direct = template
            .tokens
            .difference(&nested)
            .copied()
            .collect::<Vec<_>>();
        let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for token in direct {
            groups.entry(positions.get(&token)).or_default().push(token);
        }
        let actual_tokens = self.expand(&actual.tokens)?;
        if groups.len() > 1 {
            // 只拆同一输入位置的分支，不把两个参数传入同一别名误认成分支。
            for token in actual_tokens {
                let mut children = BTreeSet::new();
                for branches in groups.values() {
                    self.budget(0)?;
                    let child = self.token();
                    children.insert(child);
                    for branch in branches {
                        mapping.get_mut(branch).unwrap().insert(child);
                    }
                }
                self.splits.insert(token, children);
            }
        } else if let Some(branches) = groups.values().next() {
            for token in branches {
                mapping.get_mut(token).unwrap().extend(&actual_tokens);
            }
        }
        let absent = ErrorValue::default();
        for (index, field) in &template.fields {
            self.bind(
                field,
                actual.fields.get(index).unwrap_or(&absent),
                mapping,
                positions,
            )?;
        }
        for (index, variant) in &template.variants {
            self.bind(
                variant,
                actual.variants.get(index).unwrap_or(&absent),
                mapping,
                positions,
            )?;
        }
        if let Some(sequence) = &template.sequence {
            self.bind(
                &sequence.element(),
                &actual
                    .sequence
                    .as_ref()
                    .map(ErrorSequence::element)
                    .unwrap_or_default(),
                mapping,
                positions,
            )?;
        }
        Ok(())
    }

    pub(super) fn positions(
        &mut self,
        value: &ErrorValue,
        next: &mut usize,
        positions: &mut BTreeMap<usize, Vec<usize>>,
    ) -> Result<(), Diagnostic> {
        self.budget(0)?;
        // 输出位置完全相同的分支等价，不拆分无差别路径，避免身份链指数增长。
        for token in &value.tokens {
            self.budget(0)?;
            positions.entry(*token).or_default().push(*next);
        }
        *next += 1;
        for value in value.fields.values().chain(value.variants.values()) {
            self.positions(value, next, positions)?;
        }
        match &value.sequence {
            Some(ErrorSequence::Known(values)) => {
                for value in values {
                    self.positions(value, next, positions)?;
                }
            }
            Some(ErrorSequence::Unknown(value)) => self.positions(value, next, positions)?,
            None => {}
        }
        Ok(())
    }
}
