//! 数值文本沿用严格拼写；Float 特殊值只接受已有的 NaN、inf 和 -inf。

use super::decimal::Decimal;

fn numeric(value: &str) -> bool {
    value.bytes().any(|byte| byte.is_ascii_digit())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.' | b'e' | b'E'))
}

pub fn decimal(value: &str) -> Option<Decimal> {
    // 只快速排除不可能的开头，避免为这些失败输入分配 C 字符串；完整语法交给 dec。
    let head = match value.as_bytes() {
        [b'+' | b'-', rest @ ..] => rest,
        bytes => bytes,
    };
    matches!(head.first(), Some(b'0'..=b'9' | b'.'))
        .then(|| Decimal::parse(value).ok())
        .flatten()
}

pub fn float(value: &str) -> Option<f64> {
    if !numeric(value) && !matches!(value, "NaN" | "inf" | "-inf") {
        return None;
    }
    value.parse().ok()
}
