//! 保存已验证的数值常量，避免检查和生成阶段反复解析文本。
//! Decimal 边界复用 dec 的相邻可表示值，不经 Float 或近似步长。

mod range;

use super::Type;
use dec::{Context, Decimal128};
pub use range::Range;

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub enum Number {
    Int(i64),
    Decimal(Decimal128),
    Float(f64),
}

#[derive(Clone, Debug)]
pub struct Bound {
    pub operator: String,
    pub value: Number,
}

impl Number {
    pub fn literal_type(text: &str) -> Type {
        if text.contains(['e', 'E']) {
            Type::Float
        } else if text.contains('.') {
            Type::Decimal
        } else {
            Type::Int
        }
    }

    pub fn parse(text: &str, kind: &Type) -> Result<Self, &'static str> {
        let normalized = text.replace('_', "");
        let text = normalized.as_str();
        match kind {
            Type::Int => text
                .parse()
                .map(Self::Int)
                .map_err(|_| "Int pattern is outside its representation"),
            Type::Decimal => {
                let mut context = Context::<Decimal128>::default();
                let value = context.parse(text).map_err(|_| "invalid Decimal")?;
                if !value.is_finite() || context.status().inexact() {
                    return Err("Decimal literal is not exactly representable");
                }
                Ok(Self::Decimal(context.reduce(value)))
            }
            Type::Float => {
                let value = text.parse::<f64>().map_err(|_| "invalid Float pattern")?;
                if !value.is_finite() {
                    return Err("Float pattern is not finite");
                }
                Ok(Self::Float(value))
            }
            _ => unreachable!("numeric pattern type"),
        }
    }

    pub fn minimum(kind: &Type) -> Self {
        match kind {
            Type::Int => Self::Int(i64::MIN),
            Type::Decimal => {
                let mut context = Context::<Decimal128>::default();
                let infinity = context.parse("-Infinity").expect("Decimal infinity");
                Self::Decimal(context.next_plus(infinity))
            }
            _ => unreachable!("range type"),
        }
    }

    pub fn successor(self) -> Option<Self> {
        match self {
            Self::Int(value) => value.checked_add(1).map(Self::Int),
            Self::Decimal(value) => {
                let next = Context::<Decimal128>::default().next_plus(value);
                next.is_finite().then_some(Self::Decimal(next))
            }
            Self::Float(_) => unreachable!("Float has no range patterns"),
        }
    }

    pub fn maximum(kind: &Type) -> Self {
        match kind {
            Type::Int => Self::Int(i64::MAX),
            Type::Decimal => {
                let mut context = Context::<Decimal128>::default();
                let infinity = context.parse("Infinity").expect("Decimal infinity");
                Self::Decimal(context.next_minus(infinity))
            }
            _ => unreachable!("range type"),
        }
    }

    pub fn predecessor(self) -> Option<Self> {
        match self {
            Self::Int(value) => value.checked_sub(1).map(Self::Int),
            Self::Decimal(value) => {
                let previous = Context::<Decimal128>::default().next_minus(value);
                previous.is_finite().then_some(Self::Decimal(previous))
            }
            Self::Float(_) => unreachable!("Float has no range contracts"),
        }
    }
}

impl Bound {
    pub fn matches(&self, actual: Number) -> bool {
        match self.operator.as_str() {
            "<" => actual < self.value,
            "<=" => actual <= self.value,
            ">" => actual > self.value,
            ">=" => actual >= self.value,
            _ => unreachable!("checked comparison"),
        }
    }
}
