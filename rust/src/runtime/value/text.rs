//! Unicode 码点边界的薄适配；查找、拆分和 UTF-8 保证均交给 Rust 标准库。

pub fn codepoint(value: &str) -> Option<i64> {
    let mut chars = value.chars();
    let first = chars.next()?;
    chars
        .next()
        .is_none()
        .then_some(i64::from(u32::from(first)))
}

pub fn from_codepoint(value: i64) -> Option<String> {
    char::from_u32(u32::try_from(value).ok()?).map(String::from)
}

pub fn at(value: &str, index: i64) -> Option<String> {
    value
        .chars()
        .nth(usize::try_from(index).ok()?)
        .map(String::from)
}

pub fn slice(value: &str, start: i64, end: i64) -> Option<String> {
    let start = usize::try_from(start).ok()?;
    let end = usize::try_from(end).ok()?;
    if start > end {
        return None;
    }
    let mut boundaries = value
        .char_indices()
        .map(|(index, _)| index)
        .chain([value.len()]);
    let first = boundaries.nth(start)?;
    let last = if start == end {
        first
    } else {
        boundaries.nth(end - start - 1)?
    };
    Some(value[first..last].to_owned())
}

pub fn index_of(value: &str, pattern: &str) -> Option<i64> {
    value
        .find(pattern)
        .map(|offset| value[..offset].chars().count() as i64)
}

pub fn split(value: &str, separator: &str) -> Vec<String> {
    pieces(value, separator).map(str::to_owned).collect()
}

pub fn pieces<'text>(value: &'text str, separator: &'text str) -> impl Iterator<Item = &'text str> {
    value
        .split(separator)
        .filter(move |piece| !separator.is_empty() || !piece.is_empty())
}

#[derive(Clone, Copy)]
pub enum TextMode {
    Trim,
    Raw,
    Lower,
    Upper,
}
pub fn normalize(mut value: String, mode: TextMode) -> String {
    if matches!(mode, TextMode::Raw) {
        return value;
    }
    // 首尾各扫描一次；不能先 trim 再重复扫描原字符串的尾部。
    let end = value.trim_end().len();
    value.truncate(end);
    let start = value.len() - value.trim_start().len();
    if start != 0 {
        value.drain(..start);
    }
    match mode {
        TextMode::Lower => value.to_lowercase(),
        TextMode::Upper => value.to_uppercase(),
        _ => value,
    }
}
