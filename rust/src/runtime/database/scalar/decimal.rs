//! 固定精度 Decimal 转为带偏移的等宽十进制键，SQLite 排序与数值顺序相同。
//! 缩放只接受整除，不舍入，不经过 Float，也不截断超出列精度的值。

use super::{Error, Kind};
use crate::value::decimal::Decimal;
use dec::Decimal128;
use std::fmt::Write;

fn limit(precision: u32, scale: u32) -> Result<i128, Error> {
    if !(1..=34).contains(&precision) || scale > precision {
        return Err(invalid());
    }
    Ok(10_i128.pow(precision))
}

fn invalid() -> Error {
    Error::new(
        Kind::InvalidData,
        "Decimal exceeds its storage precision or scale",
    )
}

pub fn encode(value: Decimal, precision: u32, scale: u32) -> Result<String, Error> {
    let scaled = scaled(value, precision, scale)?;
    // 存储键宽度已知，直接分配最终长度，避免补零时反复扩容。
    let mut text = String::with_capacity(precision as usize + 1);
    write!(
        text,
        "{:0width$}",
        scaled + 10_i128.pow(precision),
        width = precision as usize + 1
    )
    .expect("writing Decimal to String");
    Ok(text)
}

pub fn parameter(
    value: Decimal,
    precision: u32,
    scale: u32,
    postgres: bool,
) -> Result<String, Error> {
    if postgres {
        scaled(value, precision, scale)?;
        Ok(value.to_string())
    } else {
        encode(value, precision, scale)
    }
}

impl crate::database::Row<'_> {
    pub fn decimal(&self, text: &str, precision: u32, scale: u32) -> Result<Decimal, Error> {
        match self {
            Self::Sqlite(_) => decode(text, precision, scale),
            #[cfg(feature = "postgres")]
            Self::Postgres(_) => {
                Decimal::parse(text).map_err(|message| Error::new(Kind::InvalidData, message))
            }
        }
    }
}

pub(in crate::database) fn scaled(
    value: Decimal,
    precision: u32,
    scale: u32,
) -> Result<i128, Error> {
    let limit = limit(precision, scale)?;
    let value = Decimal128::from_be_bytes(value.to_be_bytes());
    let coefficient = value.coefficient();
    let shift = value.exponent() + scale as i32;
    let scaled = if coefficient == 0 {
        0
    } else if shift >= 0 {
        coefficient
            .checked_mul(10_i128.checked_pow(shift as u32).ok_or_else(invalid)?)
            .ok_or_else(invalid)?
    } else {
        let divisor = 10_i128
            .checked_pow(shift.unsigned_abs())
            .ok_or_else(invalid)?;
        if coefficient % divisor != 0 {
            return Err(invalid());
        }
        coefficient / divisor
    };
    if scaled.unsigned_abs() >= limit as u128 {
        return Err(invalid());
    }
    Ok(scaled)
}

pub fn decode(text: &str, precision: u32, scale: u32) -> Result<Decimal, Error> {
    let limit = limit(precision, scale)?;
    // 整数解析器验证数字；额外拒绝其允许的加号，负数由下面的存储范围拒绝。
    if text.len() != precision as usize + 1 || text.starts_with('+') {
        return Err(invalid());
    }
    let shifted = text.parse::<i128>().map_err(|_| invalid())?;
    if shifted <= 0 || shifted >= limit * 2 {
        return Err(invalid());
    }
    Decimal::parse(&format!("{}E-{scale}", shifted - limit)).map_err(|_| invalid())
}
