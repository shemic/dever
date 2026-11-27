//! 编译期数值闭区间；开边界按实际 Int/Decimal 表示转换。
//! 不使用 Float 近似 Decimal，也不把空区间当成未知值域。

use super::{Bound, Number};
use crate::compiler::model::Type;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub minimum: Number,
    pub maximum: Number,
}

impl Range {
    pub fn full(kind: &Type) -> Self {
        Self {
            minimum: Number::minimum(kind),
            maximum: Number::maximum(kind),
        }
    }

    pub fn point(value: Number) -> Self {
        Self {
            minimum: value,
            maximum: value,
        }
    }

    pub fn bounds(kind: &Type, bounds: &[Bound]) -> Option<Self> {
        let mut range = Self::full(kind);
        for bound in bounds {
            match bound.operator.as_str() {
                ">" | ">=" => {
                    let minimum = if bound.operator == ">" {
                        bound.value.successor()?
                    } else {
                        bound.value
                    };
                    if minimum > range.minimum {
                        range.minimum = minimum;
                    }
                }
                "<" | "<=" => {
                    let maximum = if bound.operator == "<" {
                        bound.value.predecessor()?
                    } else {
                        bound.value
                    };
                    if maximum < range.maximum {
                        range.maximum = maximum;
                    }
                }
                _ => unreachable!("checked comparison"),
            }
        }
        (range.minimum <= range.maximum).then_some(range)
    }

    pub fn contains(self, actual: Self) -> bool {
        self.minimum <= actual.minimum && self.maximum >= actual.maximum
    }

    pub fn hull(self, other: Self) -> Self {
        Self {
            minimum: if self.minimum < other.minimum {
                self.minimum
            } else {
                other.minimum
            },
            maximum: if self.maximum > other.maximum {
                self.maximum
            } else {
                other.maximum
            },
        }
    }
}
