//! 每列按条件边界划分有限等价类，不枚举数值域或先构造多列笛卡尔积。

use super::{Fact, Types, present};
use crate::compiler::model::{
    Condition, Field, Pattern, Shape, Type,
    numeric::{Number, Range},
};

#[derive(Clone, Debug)]
pub(super) enum Cell {
    Number(Range),
    Bool(bool),
    Text(String),
    Variant(usize),
    Null,
    Present,
    Whole,
}

pub(super) fn cells(input: &Field, conditions: &[&Condition], types: &Types) -> Vec<Cell> {
    let patterns = conditions
        .iter()
        .flat_map(|condition| &condition.alternatives)
        .collect::<Vec<_>>();
    if patterns
        .iter()
        .all(|pattern| matches!(pattern, Pattern::Any))
    {
        return vec![Cell::Whole];
    }
    let kind = present(&input.kind);
    let mut cells = match kind {
        Type::Bool => vec![Cell::Bool(false), Cell::Bool(true)],
        Type::Int | Type::Decimal => {
            let range = input.range.unwrap_or_else(|| Range::full(kind));
            let mut edges = vec![range.minimum];
            for pattern in &patterns {
                match pattern {
                    Pattern::Number(value) => {
                        edges.push(*value);
                        edges.extend(value.successor());
                    }
                    Pattern::Range(range) => {
                        edges.push(range.minimum);
                        edges.extend(range.maximum.successor());
                    }
                    _ => {}
                }
            }
            edges.retain(|value| *value >= range.minimum && *value <= range.maximum);
            edges.sort_by(|a, b| a.partial_cmp(b).expect("finite numbers of one type"));
            edges.dedup();
            edges
                .iter()
                .enumerate()
                .map(|(index, minimum)| {
                    let maximum = edges
                        .get(index + 1)
                        .map(|next| {
                            next.predecessor()
                                .expect("partition has a preceding number")
                        })
                        .unwrap_or(range.maximum);
                    Cell::Number(Range {
                        minimum: *minimum,
                        maximum,
                    })
                })
                .collect()
        }
        Type::Text => {
            let mut values = patterns
                .iter()
                .filter_map(|pattern| match pattern {
                    Pattern::Text(value) => Some(value.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            values.sort();
            values.dedup();
            let mut remaining = String::new();
            while values.binary_search(&remaining).is_ok() {
                remaining.push('_');
            }
            values.push(remaining);
            values.into_iter().map(Cell::Text).collect()
        }
        Type::Named(index) => match &types.definitions[*index].shape {
            Shape::Choice(variants) => (0..variants.len()).map(Cell::Variant).collect(),
            Shape::Record(_) => vec![Cell::Present],
        },
        _ => vec![Cell::Present],
    };
    if matches!(input.kind, Type::Optional(_)) {
        cells.push(Cell::Null);
    }
    cells
}

pub(super) fn matches(pattern: &Pattern, cell: &Cell) -> bool {
    match (pattern, cell) {
        (Pattern::Any, _) => true,
        (Pattern::Null, Cell::Null) => true,
        (Pattern::Number(value), Cell::Number(actual)) => *value == actual.minimum,
        (Pattern::Range(range), Cell::Number(actual)) => {
            actual.minimum >= range.minimum && actual.minimum <= range.maximum
        }
        (Pattern::Bool(value), Cell::Bool(actual)) => value == actual,
        (Pattern::Text(value), Cell::Text(actual)) => value == actual,
        (Pattern::Variant(index, _), Cell::Variant(actual)) => index == actual,
        _ => false,
    }
}

pub(super) fn fact(cell: &Cell, input: &Field) -> Fact {
    Fact {
        range: match cell {
            Cell::Number(range) => Some(*range),
            Cell::Whole => input.guaranteed_range(),
            _ => None,
        },
        boolean: if let Cell::Bool(value) = cell {
            Some(*value)
        } else {
            None
        },
        present: !(matches!(cell, Cell::Null)
            || matches!(cell, Cell::Whole) && matches!(input.kind, Type::Optional(_))),
        absent: matches!(cell, Cell::Null),
        variants: match cell {
            Cell::Variant(index) => Some([*index].into()),
            Cell::Null => Some(Default::default()),
            _ => None,
        },
    }
}

pub(super) fn union(previous: Fact, next: Fact) -> Fact {
    Fact {
        range: previous.range.zip(next.range).map(|(a, b)| a.hull(b)),
        boolean: previous
            .boolean
            .filter(|value| Some(*value) == next.boolean),
        present: previous.present && next.present,
        absent: previous.absent && next.absent,
        variants: previous.variants.zip(next.variants).map(|(mut a, b)| {
            a.extend(b);
            a
        }),
    }
}

pub(super) fn witness(cell: &Cell, input: &Field, types: &Types) -> String {
    match cell {
        Cell::Number(range) => match range.minimum {
            Number::Int(value) => value.to_string(),
            Number::Decimal(value) => value.to_string(),
            Number::Float(_) => unreachable!("Float is not partitioned"),
        },
        Cell::Bool(value) => value.to_string(),
        Cell::Text(value) => format!("{value:?}"),
        Cell::Null => "null".into(),
        Cell::Present => "<non-null value>".into(),
        Cell::Whole => "<any value>".into(),
        Cell::Variant(index) => {
            let Type::Named(definition) = present(&input.kind) else {
                unreachable!()
            };
            let Shape::Choice(variants) = &types.definitions[*definition].shape else {
                unreachable!()
            };
            variants[*index].name.clone()
        }
    }
}
