//! 按结合性保留括号与求值顺序，文本转义只输出语言支持的形式。

use crate::syntax::ast::{Expression, ExpressionKind, Literal};

pub(super) fn expr(expression: &Expression, minimum: u8) -> String {
    match &expression.kind {
        ExpressionKind::Rule(rule) => format!("rule {}", super::flow::rule_block(rule)),
        ExpressionKind::Loop(l) => format!("loop {}", super::flow::iteration(l, Some(""))),
        ExpressionKind::Channel(element, capacity) => format!(
            "channel<{}>({})",
            super::type_ref(element),
            expr(capacity, 0)
        ),
        ExpressionKind::Literal(value) => literal(value),
        ExpressionKind::Name(name) => name.clone(),
        ExpressionKind::Field(value, name) => format!("{}.{name}", expr(value, 7)),
        ExpressionKind::Call(target, arguments)
            if target.data_read().is_some()
                && let [
                    Expression {
                        kind: ExpressionKind::Map(options),
                        ..
                    },
                ] = arguments.as_slice() =>
        {
            let args = options
                .iter()
                .map(|(key, value)| {
                    let value = expr(value, 0);
                    if matches!(&key.kind, ExpressionKind::Name(n) if n == "where") {
                        value
                    } else {
                        format!("{} = {value}", expr(key, 0))
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}({args})", expr(target, 7))
        }
        ExpressionKind::Call(target, arguments) => format!(
            "{}({})",
            expr(target, 7),
            arguments
                .iter()
                .map(|value| expr(value, 0))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ExpressionKind::Unary(operator, value) => {
            let separator = if operator == "not" { " " } else { "" };
            let value = format!("{operator}{separator}{}", expr(value, 6));
            if minimum > 6 {
                format!("({value})")
            } else {
                value
            }
        }
        ExpressionKind::Binary(operator, left, right) => {
            let priority = match operator.as_str() {
                "or" => 1,
                "and" => 2,
                "==" | "!=" | "<" | "<=" | ">" | ">=" => 3,
                "+" | "-" => 4,
                "*" | "/" | "//" | "%" => 5,
                _ => unreachable!("parsed binary operator"),
            };
            let value = format!(
                "{} {operator} {}",
                expr(left, priority),
                expr(right, priority + 1)
            );
            if minimum > priority {
                format!("({value})")
            } else {
                value
            }
        }
        ExpressionKind::List(values) => format!(
            "[{}]",
            values
                .iter()
                .map(|value| expr(value, 0))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        ExpressionKind::Map(values) => fields(
            "",
            &values
                .iter()
                .map(|(key, value)| format!("{} = {}", expr(key, 0), expr(value, 0)))
                .collect::<Vec<_>>(),
        ),
        ExpressionKind::Record(name, values) => fields(
            name,
            &values
                .iter()
                .map(|(key, value)| format!("{key} = {}", expr(value, 0)))
                .collect::<Vec<_>>(),
        ),
    }
}

fn fields(name: &str, values: &[String]) -> String {
    let prefix = if name.is_empty() {
        String::new()
    } else {
        format!("{name} ")
    };
    if values.is_empty() {
        return format!("{prefix}{{}}");
    }
    let inline = format!("{prefix}{{ {} }}", values.join(", "));
    if inline.len() <= 100 && !inline.contains('\n') {
        inline
    } else {
        format!("{prefix}{{\n{}\n}}", super::indent(&values.join("\n")))
    }
}

pub(super) fn literal(value: &Literal) -> String {
    match value {
        Literal::Number(value) => value.replace('_', ""),
        Literal::Text(value) => text(value),
        Literal::Bool(value) => value.to_string(),
        Literal::Null => "null".into(),
    }
}

pub(super) fn text(value: &str) -> String {
    let mut result = String::from("\"");
    for character in value.chars() {
        match character {
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '\\' => result.push_str("\\\\"),
            '"' => result.push_str("\\\""),
            value if value.is_control() => result.push_str(&format!("\\u{{{:X}}}", value as u32)),
            value => result.push(value),
        }
    }
    result.push('"');
    result
}
