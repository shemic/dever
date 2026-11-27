//! 手工节点必须保持后序合同；先计算实际展开规模，再一次写入，防止共享子图爆炸。

use super::*;
use crate::wire::{MAX_BYTES, MAX_VALUES};

#[derive(Clone, Copy)]
struct Size {
    bytes: usize,
    values: usize,
    depth: usize,
}

pub fn stringify(root: i64, nodes: &[Value]) -> Result<String, WriteError> {
    let fail = |node, message: &str| WriteError {
        node,
        message: message.into(),
    };
    if nodes.len() > MAX_VALUES {
        return Err(fail(root, "JSON node count exceeds 65536 values"));
    }
    let root_index = usize::try_from(root)
        .ok()
        .filter(|root| *root < nodes.len())
        .ok_or_else(|| fail(root, "JSON root does not refer to a document node"))?;
    let mut sizes = Vec::with_capacity(nodes.len());
    for (index, value) in nodes.iter().enumerate() {
        let node = index as i64;
        let mut size = Size {
            bytes: 0,
            values: 1,
            depth: 0,
        };
        match value {
            Value::Null => size.bytes = 4,
            Value::Boolean(value) => size.bytes = if *value { 4 } else { 5 },
            Value::Number(raw) => {
                if !matches!(raw.as_bytes().first(), Some(b'-' | b'0'..=b'9'))
                    || !serde_json::from_str::<&serde_json::value::RawValue>(raw)
                        .is_ok_and(|value| value.get() == raw)
                {
                    return Err(fail(node, "invalid JSON number"));
                }
                size.bytes = raw.len();
            }
            Value::String(text) => size.bytes = string_size(text),
            Value::Array(children) => {
                size.bytes = 2;
                size.depth = 1;
                for (position, child) in children.iter().enumerate() {
                    size.bytes += usize::from(position != 0);
                    add(&mut size, *child, &sizes, node)?;
                }
            }
            Value::Object(members) => {
                size.bytes = 2;
                size.depth = 1;
                for (position, (name, child)) in members.iter().enumerate() {
                    size.bytes += string_size(name) + 1 + usize::from(position != 0);
                    add(&mut size, *child, &sizes, node)?;
                }
            }
        }
        check(size, node)?;
        sizes.push(size);
    }
    let mut bytes = Vec::with_capacity(sizes[root_index].bytes);
    write(root_index, nodes, &mut bytes);
    Ok(String::from_utf8(bytes).expect("JSON output is UTF-8"))
}

fn add(size: &mut Size, child: i64, sizes: &[Size], node: i64) -> Result<(), WriteError> {
    let child = usize::try_from(child)
        .ok()
        .and_then(|index| sizes.get(index))
        .ok_or_else(|| WriteError {
            node,
            message: "JSON child must precede parent".into(),
        })?;
    size.bytes += child.bytes;
    size.values += child.values;
    size.depth = size.depth.max(child.depth + 1);
    check(*size, node)
}

fn check(size: Size, node: i64) -> Result<(), WriteError> {
    let message = if size.bytes > MAX_BYTES {
        "JSON exceeds 16 MiB"
    } else if size.values > MAX_VALUES {
        "JSON value limit exceeded"
    } else if size.depth > MAX_DEPTH {
        "JSON nesting exceeds configured limit"
    } else {
        return Ok(());
    };
    Err(WriteError {
        node,
        message: message.into(),
    })
}

fn string_size(text: &str) -> usize {
    text.len()
        + 2
        + text
            .bytes()
            .map(|byte| match byte {
                b'"' | b'\\' | 8 | 12 | b'\n' | b'\r' | b'\t' => 1,
                0..=31 => 5,
                _ => 0,
            })
            .sum::<usize>()
}

fn write(index: usize, nodes: &[Value], output: &mut Vec<u8>) {
    match &nodes[index] {
        Value::Null => output.extend_from_slice(b"null"),
        Value::Boolean(value) => output.extend_from_slice(if *value { b"true" } else { b"false" }),
        Value::Number(raw) => output.extend_from_slice(raw.as_bytes()),
        Value::String(text) => {
            serde_json::to_writer(output, text).expect("writing a string to Vec")
        }
        Value::Array(children) => {
            output.push(b'[');
            for (position, child) in children.iter().enumerate() {
                if position != 0 {
                    output.push(b',');
                }
                write(*child as usize, nodes, output);
            }
            output.push(b']');
        }
        Value::Object(members) => {
            output.push(b'{');
            for (position, (name, child)) in members.iter().enumerate() {
                if position != 0 {
                    output.push(b',');
                }
                serde_json::to_writer(&mut *output, name).expect("writing a string to Vec");
                output.push(b':');
                write(*child as usize, nodes, output);
            }
            output.push(b'}');
        }
    }
}
