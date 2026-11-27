//! 逐轴筛候选行，计入条件匹配与候选展开；超预算是未证明，不是规则错误。

use super::{
    Fact, PROOF_BUDGET, Types,
    partition::{self},
    present,
};
use crate::compiler::model::{Condition, Field, Pattern, Shape, Type};
use crate::syntax::{diagnostic::Diagnostic, source::Span};

pub(super) fn prove(
    inputs: &[Field],
    rows: &[Vec<Condition>],
    types: &Types,
    span: Span,
) -> Result<(usize, Vec<Vec<Fact>>), Diagnostic> {
    let mut work = Work { used: 0, span };
    let mut axes = Vec::new();
    let mut facts = vec![Vec::with_capacity(inputs.len()); rows.len()];
    for (column, input) in inputs.iter().enumerate() {
        let conditions = rows.iter().map(|row| &row[column]).collect::<Vec<_>>();
        check_errors(input, &conditions, types, &mut work)?;
        work.spend(conditions.iter().map(|cell| cell.alternatives.len()).sum())?;
        let cells = partition::cells(input, &conditions, types);
        let mut partitions = Vec::new();
        let mut column_facts: Vec<Option<Fact>> = vec![None; rows.len()];
        for cell in cells {
            work.spend(1)?;
            // other 是整列显式条件的补集，不能随当前候选行改变含义。
            let mut explicit = false;
            let mut accepted = Vec::with_capacity(rows.len());
            for condition in &conditions {
                let mut yes = false;
                let mut other = false;
                for pattern in &condition.alternatives {
                    work.spend(1)?;
                    if matches!(pattern, Pattern::Other) {
                        other = true;
                    } else if partition::matches(pattern, &cell) {
                        yes = true;
                        explicit |= !matches!(pattern, Pattern::Any);
                    }
                }
                accepted.push((yes, other));
            }
            let accepted = accepted
                .into_iter()
                .map(|(yes, other)| yes || (other && !explicit))
                .collect::<Vec<_>>();
            for (row, accepted) in accepted.iter().enumerate() {
                work.spend(1)?;
                if !accepted {
                    continue;
                }
                let next = partition::fact(&cell, input);
                column_facts[row] = Some(match column_facts[row].take() {
                    None => next,
                    Some(previous) => partition::union(previous, next),
                });
            }
            partitions.push((cell, accepted));
        }
        for (row, fact) in column_facts.into_iter().enumerate() {
            let Some(fact) = fact else {
                return Err(Diagnostic::new(
                    "C009",
                    "rule row is outside its declared input domain",
                    rows[row][column].span,
                ));
            };
            facts[row].push(fact);
        }
        axes.push(partitions);
    }
    // 显式栈避免列数变成 Rust 调用栈深度。路径只保存所选等价类索引。
    let mut pending = vec![(0, (0..rows.len()).collect::<Vec<_>>(), Vec::<usize>::new())];
    let mut reached = vec![false; rows.len()];
    while let Some((column, candidates, path)) = pending.pop() {
        work.spend(1)?;
        if column == inputs.len() {
            if candidates.len() != 1 {
                let witness = path
                    .iter()
                    .enumerate()
                    .map(|(column, cell)| {
                        format!(
                            "{} = {}",
                            inputs[column].name,
                            partition::witness(&axes[column][*cell].0, &inputs[column], types)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let message = if candidates.is_empty() {
                    format!("rule does not cover: {witness}")
                } else {
                    format!("rule rows overlap: {witness}")
                };
                let mut diagnostic = Diagnostic::new("C009", message, span);
                for row in &candidates {
                    diagnostic
                        .related
                        .push((rows[*row][0].span, format!("matching row {}", row + 1)));
                }
                return Err(diagnostic);
            }
            reached[candidates[0]] = true;
            continue;
        }
        for (cell, (_, accepted)) in axes[column].iter().enumerate().rev() {
            work.spend(candidates.len() + 1)?;
            let next = candidates
                .iter()
                .copied()
                .filter(|row| accepted[*row])
                .collect();
            let mut path = path.clone();
            path.push(cell);
            pending.push((column + 1, next, path));
        }
    }
    if let Some(row) = reached.iter().position(|reached| !reached) {
        return Err(Diagnostic::new(
            "C009",
            "rule row is outside its declared input domain",
            rows[row][0].span,
        ));
    }
    Ok((work.used, facts))
}

fn check_errors(
    input: &Field,
    conditions: &[&Condition],
    types: &Types,
    work: &mut Work,
) -> Result<(), Diagnostic> {
    let Type::Named(index) = present(&input.kind) else {
        return Ok(());
    };
    let Shape::Choice(variants) = &types.definitions[*index].shape else {
        return Ok(());
    };
    let mut explicit = std::collections::HashSet::new();
    let (mut any, mut other) = (None, None);
    for condition in conditions {
        for pattern in &condition.alternatives {
            work.spend(1)?;
            match pattern {
                Pattern::Variant(index, _) => {
                    explicit.insert(*index);
                }
                Pattern::Any => any = Some(condition.span),
                Pattern::Other => other = Some(condition.span),
                _ => {}
            }
        }
    }
    for (index, variant) in variants
        .iter()
        .enumerate()
        .filter(|(_, variant)| variant.error)
    {
        work.spend(1)?;
        if let Some(span) = any.or_else(|| {
            if explicit.contains(&index) {
                None
            } else {
                other
            }
        }) {
            return Err(Diagnostic::new(
                "C011",
                format!("error variant {} must be handled explicitly", variant.name),
                span,
            ));
        }
    }
    Ok(())
}

struct Work {
    used: usize,
    span: Span,
}

impl Work {
    fn spend(&mut self, amount: usize) -> Result<(), Diagnostic> {
        if amount > PROOF_BUDGET - self.used {
            return Err(Diagnostic::new(
                "C015",
                "rule proof work budget exceeded; coverage has not been proved",
                self.span,
            ));
        }
        self.used += amount;
        Ok(())
    }
}
