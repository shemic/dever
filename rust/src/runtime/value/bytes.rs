//! 不可变切片共享 bytes 存储；只有转换、构造和连接需要分配内容。

use crate::Bytes;

pub fn to_text(bytes: &[u8]) -> Result<String, &'static str> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| "invalid UTF-8")
}

pub fn from_ints(values: &[i64]) -> Result<Bytes, &'static str> {
    let mut bytes = Vec::with_capacity(values.len());
    for value in values {
        bytes.push(u8::try_from(*value).map_err(|_| "byte value must be between 0 and 255")?);
    }
    Ok(bytes.into())
}

pub fn slice(bytes: &Bytes, start: i64, end: i64) -> Result<Bytes, &'static str> {
    let start = usize::try_from(start).map_err(|_| "invalid byte slice range")?;
    let end = usize::try_from(end).map_err(|_| "invalid byte slice range")?;
    bytes
        .get(start..end)
        .map(|range| bytes.slice_ref(range))
        .ok_or("invalid byte slice range")
}

pub fn at(bytes: &[u8], index: i64) -> Option<i64> {
    usize::try_from(index)
        .ok()
        .and_then(|index| bytes.get(index))
        .copied()
        .map(i64::from)
}

pub fn concat(left: Bytes, right: &[u8]) -> Bytes {
    // bytes 库直接复用独占缓冲及容量；存在别名时由库复制，不手写共享判断。
    let mut bytes = bytes::BytesMut::from(left);
    bytes.extend_from_slice(right);
    bytes.freeze()
}

pub fn checked_sum(bytes: &[u8]) -> Option<i64> {
    bytes.chunks(4096).try_fold(0i64, |total, block| {
        // 每块最多 4096 × 255，局部加法不会溢出，交由 rustc 向量化。
        let increment = block
            .iter()
            .fold(0i64, |sum, byte| sum.wrapping_add(i64::from(*byte)));
        // 字节非负，整块检查与逐项检查的溢出结果相同。
        total.checked_add(increment)
    })
}

pub fn from_base64(text: &str) -> Result<Bytes, &'static str> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map(Into::into)
        .map_err(|_| "invalid base64")
}
