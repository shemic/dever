//! 语言唯一的命名规则，源码路径与声明使用相同的值名称约束。

use super::{diagnostic::Diagnostic, source::Span};

pub enum Style {
    Value,
    Function,
    Type,
}

pub fn snake(name: &str) -> bool {
    name.starts_with(|value: char| value.is_ascii_lowercase())
        && name.split('_').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|value| value.is_ascii_lowercase() || value.is_ascii_digit())
        })
}

pub fn validate(name: &str, style: Style, span: Span) -> Result<(), Diagnostic> {
    let (valid, required) = match style {
        Style::Value => (snake(name), "lower_snake_case"),
        Style::Function => (
            name.starts_with(|value: char| value.is_ascii_lowercase())
                && name.bytes().all(|value| value.is_ascii_alphanumeric()),
            "lowerCamelCase",
        ),
        Style::Type => (
            name.starts_with(|value: char| value.is_ascii_uppercase())
                && name.bytes().all(|value| value.is_ascii_alphanumeric()),
            "UpperCamelCase",
        ),
    };
    if valid {
        Ok(())
    } else {
        Err(Diagnostic::new(
            "C002",
            format!("'{name}' requires ASCII {required}"),
            span,
        ))
    }
}
