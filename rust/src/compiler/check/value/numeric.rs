//! 区间只用于静态事实；可能溢出时不编造范围，确定故障才在编译期拒绝。

pub(super) use crate::compiler::model::numeric::{Number, Range};
use crate::compiler::model::{Binary, Expression, ExpressionKind};
use crate::syntax::{diagnostic::Diagnostic, source::Span};

pub(super) fn negate(range: Option<Range>, span: Span) -> Result<Option<Range>, Diagnostic> {
    let Some(range) = range else { return Ok(None) };
    match (range.minimum, range.maximum) {
        (Number::Int(minimum), Number::Int(maximum)) => {
            integer_range(-(maximum as i128), -(minimum as i128), span).map(Some)
        }
        (Number::Decimal(minimum), Number::Decimal(maximum)) => {
            let mut context = dec::Context::<dec::Decimal128>::default();
            Ok(Some(Range {
                minimum: Number::Decimal(context.minus(maximum)),
                maximum: Number::Decimal(context.minus(minimum)),
            }))
        }
        (Number::Float(_), Number::Float(_)) => Ok(None),
        _ => unreachable!("one interval has one numeric type"),
    }
}

pub(super) fn calculate(
    operation: Binary,
    left: Option<Range>,
    right: Option<Range>,
    span: Span,
) -> Result<Option<Range>, Diagnostic> {
    let (Some(left), Some(right)) = (left, right) else {
        return Ok(None);
    };
    if matches!(left.minimum, Number::Float(_)) {
        return Ok(None);
    }
    if let (Number::Int(a), Number::Int(b), Number::Int(c), Number::Int(d)) =
        (left.minimum, left.maximum, right.minimum, right.maximum)
    {
        return integer(operation, a as i128, b as i128, c as i128, d as i128, span).map(Some);
    }
    let zero = Number::Decimal(dec::Decimal128::ZERO);
    if operation == Binary::Divide && right.minimum <= zero && right.maximum >= zero {
        return if right.minimum == right.maximum {
            Err(fault(span))
        } else {
            Ok(None)
        };
    }
    let constant = left.minimum == left.maximum && right.minimum == right.maximum;
    let mut values = Vec::with_capacity(4);
    for left in [left.minimum, left.maximum] {
        for right in [right.minimum, right.maximum] {
            let Some(value) = apply(operation, left, right) else {
                return if constant { Err(fault(span)) } else { Ok(None) };
            };
            values.push(value);
        }
    }
    values.sort_by(|a, b| a.partial_cmp(b).expect("finite numbers of the same type"));
    Ok(Some(Range {
        minimum: values[0],
        maximum: values[3],
    }))
}

// 用宽整数计算数学区间，再取成功结果与 Int 值域的交集；运行故障不会成为成功值。
fn integer_range(minimum: i128, maximum: i128, span: Span) -> Result<Range, Diagnostic> {
    let minimum = minimum.max(i64::MIN as i128);
    let maximum = maximum.min(i64::MAX as i128);
    if minimum > maximum {
        return Err(fault(span));
    }
    Ok(Range {
        minimum: Number::Int(minimum as i64),
        maximum: Number::Int(maximum as i64),
    })
}

fn integer(
    operation: Binary,
    a: i128,
    b: i128,
    c: i128,
    d: i128,
    span: Span,
) -> Result<Range, Diagnostic> {
    let (minimum, maximum) = match operation {
        Binary::Add => (a + c, b + d),
        Binary::Subtract => (a - d, b - c),
        Binary::Multiply => {
            let values = [a * c, a * d, b * c, b * d];
            (*values.iter().min().unwrap(), *values.iter().max().unwrap())
        }
        Binary::Quotient | Binary::Remainder => {
            if c == 0 && d == 0 || a == b && a == i64::MIN as i128 && c == -1 && d == -1 {
                return Err(fault(span));
            }
            if operation == Binary::Remainder {
                if a == b && c == d {
                    (a % c, a % c)
                } else {
                    let magnitude = c.abs().max(d.abs()) - 1;
                    (a.min(0).max(-magnitude), b.max(0).min(magnitude))
                }
            } else {
                let mut divisors = vec![c, d];
                if c <= -1 && d >= -1 {
                    divisors.push(-1);
                }
                if c <= 1 && d >= 1 {
                    divisors.push(1);
                }
                let values = divisors
                    .into_iter()
                    .filter(|value| *value != 0)
                    .flat_map(|value| [a / value, b / value])
                    .collect::<Vec<_>>();
                (*values.iter().min().unwrap(), *values.iter().max().unwrap())
            }
        }
        _ => unreachable!("checked integer operator"),
    };
    integer_range(minimum, maximum, span)
}

fn apply(operation: Binary, left: Number, right: Number) -> Option<Number> {
    match (left, right) {
        (Number::Decimal(left), Number::Decimal(right)) => {
            let mut context = dec::Context::<dec::Decimal128>::default();
            let value = match operation {
                Binary::Add => context.add(left, right),
                Binary::Subtract => context.sub(left, right),
                Binary::Multiply => context.mul(left, right),
                Binary::Divide => context.div(left, right),
                _ => unreachable!("checked Decimal operator"),
            };
            (value.is_finite() && !context.status().invalid_operation())
                .then_some(Number::Decimal(value))
        }
        _ => unreachable!("checked numeric operands"),
    }
}

pub(super) fn compare(operation: Binary, left: &Expression, right: &Expression) -> Option<bool> {
    if let (Some(left), Some(right)) = (left.known_bool, right.known_bool) {
        return Some(ordering(operation, left.cmp(&right)));
    }
    if let (ExpressionKind::Text(left), ExpressionKind::Text(right)) = (&left.kind, &right.kind) {
        return Some(ordering(operation, left.cmp(right)));
    }
    let (Some(left), Some(right)) = (left.range, right.range) else {
        return None;
    };
    match operation {
        Binary::Equal | Binary::NotEqual => {
            let equal = if left.minimum == left.maximum && right.minimum == right.maximum {
                Some(left.minimum == right.minimum)
            } else if left.maximum < right.minimum || right.maximum < left.minimum {
                Some(false)
            } else {
                None
            };
            equal.map(|equal| equal == (operation == Binary::Equal))
        }
        Binary::Less if left.maximum < right.minimum => Some(true),
        Binary::Less if left.minimum >= right.maximum => Some(false),
        Binary::LessEqual if left.maximum <= right.minimum => Some(true),
        Binary::LessEqual if left.minimum > right.maximum => Some(false),
        Binary::Greater if left.minimum > right.maximum => Some(true),
        Binary::Greater if left.maximum <= right.minimum => Some(false),
        Binary::GreaterEqual if left.minimum >= right.maximum => Some(true),
        Binary::GreaterEqual if left.maximum < right.minimum => Some(false),
        _ => None,
    }
}

fn ordering(operation: Binary, order: std::cmp::Ordering) -> bool {
    use std::cmp::Ordering::*;
    match operation {
        Binary::Equal => order == Equal,
        Binary::NotEqual => order != Equal,
        Binary::Less => order == Less,
        Binary::LessEqual => order != Greater,
        Binary::Greater => order == Greater,
        Binary::GreaterEqual => order != Less,
        _ => unreachable!("comparison operator"),
    }
}

fn fault(span: Span) -> Diagnostic {
    Diagnostic::new("C008", "this arithmetic operation always faults", span)
}
