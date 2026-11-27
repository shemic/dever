//! 保留旧版已验证的 Decimal128、常量编码和局部上下文；不重新实现十进制算法。

use dec::{Context, Decimal128};
use std::sync::LazyLock;

static CONTEXT: LazyLock<Context<Decimal128>> = LazyLock::new(Context::default);

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Decimal(Decimal128);

impl Decimal {
    pub const ZERO: Self = Self(Decimal128::ZERO);

    pub fn context() -> Context<Decimal128> {
        CONTEXT.clone()
    }

    pub const fn from_be_bytes(mut bytes: [u8; 16]) -> Self {
        if cfg!(target_endian = "little") {
            bytes.reverse();
        }
        Self(Decimal128::from_ne_bytes(bytes))
    }

    pub fn to_be_bytes(self) -> [u8; 16] {
        u128::from_ne_bytes(self.0.to_ne_bytes()).to_be_bytes()
    }

    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let mut context = CONTEXT.clone();
        let value = context.parse(text).map_err(|_| "invalid Decimal")?;
        if !value.is_finite() || context.status().inexact() {
            return Err("Decimal literal is not exactly representable");
        }
        Ok(Self(value))
    }

    #[inline]
    pub fn from_int(value: i64) -> Self {
        // 保留旧优化：常见整数使用 dec 的直接编码，较大整数交给库转换。
        Self(if let Ok(narrow) = i32::try_from(value) {
            Decimal128::from(narrow)
        } else if let Ok(narrow) = u32::try_from(value) {
            Decimal128::from(narrow)
        } else {
            Decimal128::from(value)
        })
    }

    pub fn round(self, places: i64) -> Option<Self> {
        let exponent = i32::try_from(places.checked_neg()?).ok()?;
        if !(-6176..=6111).contains(&exponent) {
            return None;
        }
        let mut context = CONTEXT.clone();
        let mut quantum = Decimal128::ONE;
        context.set_exponent(&mut quantum, exponent);
        let value = context.quantize(self.0, quantum);
        if context.status().underflow() || context.status().invalid_context() {
            return None;
        }
        Self::checked(value, &context)
    }

    #[inline]
    pub fn checked_add(self, other: Self, context: &mut Context<Decimal128>) -> Option<Self> {
        context.clear_status();
        Self::checked(context.add(self.0, other.0), context)
    }

    #[inline]
    pub fn checked_sub(self, other: Self, context: &mut Context<Decimal128>) -> Option<Self> {
        context.clear_status();
        Self::checked(context.sub(self.0, other.0), context)
    }

    #[inline]
    pub fn checked_mul(self, other: Self, context: &mut Context<Decimal128>) -> Option<Self> {
        context.clear_status();
        Self::checked(context.mul(self.0, other.0), context)
    }

    #[inline]
    pub fn checked_div(self, other: Self, context: &mut Context<Decimal128>) -> Option<Self> {
        context.clear_status();
        Self::checked(context.div(self.0, other.0), context)
    }

    fn checked(value: Decimal128, context: &Context<Decimal128>) -> Option<Self> {
        let status = context.status();
        (!status.overflow()
            && !status.invalid_operation()
            && !status.division_by_zero()
            && !status.division_undefined())
        .then_some(Self(value))
    }
}

impl std::ops::Neg for Decimal {
    type Output = Self;
    fn neg(self) -> Self {
        Self(-self.0)
    }
}

impl std::fmt::Display for Decimal {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let normalized = Context::<Decimal128>::default().reduce(self.0);
        if normalized.is_zero() {
            output.write_str("0")
        } else {
            std::fmt::Display::fmt(&normalized, output)
        }
    }
}

#[cfg(feature = "wire")]
impl serde::Serialize for Decimal {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[cfg(feature = "wire")]
impl<'de> serde::Deserialize<'de> for Decimal {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct DecimalText;
        impl<'de> serde::de::Visitor<'de> for DecimalText {
            type Value = Decimal;
            fn expecting(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                output.write_str("an exact Decimal string")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Decimal, E> {
                Decimal::parse(value).map_err(E::custom)
            }
        }
        decoder.deserialize_str(DecimalText)
    }
}
