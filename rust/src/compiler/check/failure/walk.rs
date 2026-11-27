//! walk 只对实际产生的元素建立义务；提前停止时仍须处理留在状态中的错误。

use super::{fold::Reachable, *};

impl State<'_> {
    pub(super) fn walk(
        &mut self,
        seed: &Expression,
        state: usize,
        update: &Expression,
        rows: &[LoopRow],
    ) -> Result<ErrorValue, Diagnostic> {
        let seed = self.expression(seed)?;
        if self.terminated || rows.iter().all(LoopRow::takes_none) {
            return Ok(ErrorValue::sequence(ErrorSequence::Known(Vec::new())));
        }
        let mut invariant = Reachable::of(&seed);
        loop {
            let mut probe = self.clone();
            probe.values[state] = probe.reachable(&invariant, 0)?;
            let step = probe.expression(update)?;
            let next_state = step
                .variants
                .get(&0)
                .and_then(|next| next.fields.get(&1))
                .cloned()
                .unwrap_or_default();
            let mut next = invariant.clone();
            if !probe.terminated {
                next.join(&Reachable::of(&next_state));
            }
            self.work = probe.work;
            if next == invariant {
                break;
            }
            invariant = next;
        }
        let input = self.reachable(&invariant, 0)?;
        self.values[state] = input.clone();
        let terminated = self.terminated;
        let step = self.expression(update)?;
        self.terminated = terminated;
        let mut fields = step
            .variants
            .get(&0)
            .map(|next| next.fields.clone())
            .unwrap_or_default();
        let item = fields.remove(&0).unwrap_or_default();
        let remaining = fields.remove(&1).unwrap_or_default();
        let input = self.normalize(input)?;
        let seed = self.normalize(seed)?;
        self.pending = self.expand(&self.pending.clone())?;
        self.pending
            .retain(|token| !input.tokens.contains(token) && !step.tokens.contains(token));
        if rows.iter().all(LoopRow::short_circuit) {
            self.pending.extend(&remaining.tokens);
        } else {
            // 耗尽一定经过 Done；next 自身已证明在 Done 路径处理了输入状态。
            self.pending.retain(|token| !seed.tokens.contains(token));
        }
        self.pending.extend(&item.tokens);
        Ok(ErrorValue::sequence(ErrorSequence::Unknown(Box::new(item))))
    }
}
