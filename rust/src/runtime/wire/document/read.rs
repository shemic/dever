//! 同一事件遍历可只验证或构造后序节点；原文数字不转浮点，普通键借用输入。

use super::*;
use crate::wire::{MAX_BYTES, MAX_VALUES};
use json_event_parser::{JsonEvent, LowLevelJsonParser};
use std::{borrow::Cow, collections::HashSet};

pub fn parse(source: &str) -> Result<(i64, Vec<Value>), ParseError> {
    let (shape, nodes) = read::<true, true>(source, MAX_DEPTH)?;
    Ok(((shape.values - 1) as i64, nodes))
}

pub(crate) fn shape(source: &str) -> Result<Shape, ParseError> {
    read::<false, true>(source, crate::wire::MAX_DEPTH).map(|(shape, _)| shape)
}

pub(crate) fn trusted_shape(source: &str) -> Shape {
    read::<false, false>(source, crate::wire::MAX_DEPTH)
        .expect("validated JSON child")
        .0
}

enum Frame<'a> {
    Array(Vec<i64>),
    Object {
        members: Map<String, i64>,
        key: Option<Cow<'a, str>>,
    },
    Keys(HashSet<Cow<'a, str>>),
    Count,
}

fn error(source: &str, offset: usize, message: impl Into<String>) -> ParseError {
    ParseError {
        position: source[..offset].chars().count() as i64,
        message: message.into(),
    }
}

fn read<const BUILD: bool, const VALIDATE: bool>(
    source: &str,
    max_depth: usize,
) -> Result<(Shape, Vec<Value>), ParseError> {
    if VALIDATE && source.len() > MAX_BYTES {
        return Err(error(source, source.len(), "JSON exceeds 16 MiB"));
    }
    let mut parser = LowLevelJsonParser::new();
    let mut offset = 0;
    let mut frames = Vec::new();
    let mut nodes = Vec::new();
    let mut values = 0;
    let mut depth = 0;
    loop {
        let result = parser.parse_next(&source.as_bytes()[offset..], true);
        offset += result.consumed_bytes;
        let Some(event) = result.event else { continue };
        let event =
            event.map_err(|e| error(source, e.location().start.offset as usize, e.message()))?;
        let node = match event {
            JsonEvent::StartArray | JsonEvent::StartObject => {
                if VALIDATE && frames.len() == max_depth {
                    return Err(error(
                        source,
                        offset,
                        "JSON nesting exceeds configured limit",
                    ));
                }
                values += 1;
                frames.push(if BUILD && event == JsonEvent::StartArray {
                    Frame::Array(Vec::new())
                } else if BUILD {
                    Frame::Object {
                        members: Map::with_capacity(0),
                        key: None,
                    }
                } else if VALIDATE && event == JsonEvent::StartObject {
                    Frame::Keys(HashSet::new())
                } else {
                    Frame::Count
                });
                depth = depth.max(frames.len());
                None
            }
            JsonEvent::ObjectKey(key) => {
                match frames.last_mut().expect("object key frame") {
                    Frame::Object {
                        members,
                        key: current,
                    } => {
                        if members.get(key.as_ref()).is_some() {
                            return Err(error(source, offset, "duplicate JSON object key"));
                        }
                        *current = Some(key);
                    }
                    Frame::Keys(seen) => {
                        if !seen.insert(key) {
                            return Err(error(source, offset, "duplicate JSON object key"));
                        }
                    }
                    Frame::Count => {}
                    Frame::Array(_) => unreachable!("object key in array"),
                }
                None
            }
            JsonEvent::EndArray | JsonEvent::EndObject => {
                let frame = frames.pop().expect("balanced JSON event");
                match frame {
                    Frame::Array(children) => Some(Value::Array(children)),
                    Frame::Object { members, .. } => Some(Value::Object(members)),
                    Frame::Keys(_) | Frame::Count => None,
                }
            }
            JsonEvent::Eof => break,
            event => {
                values += 1;
                if BUILD {
                    Some(match event {
                        JsonEvent::Null => Value::Null,
                        JsonEvent::Boolean(value) => Value::Boolean(value),
                        JsonEvent::Number(raw) => Value::Number(raw.into_owned()),
                        JsonEvent::String(text) => Value::String(text.into_owned()),
                        _ => unreachable!("scalar event"),
                    })
                } else {
                    None
                }
            }
        };
        if VALIDATE && values > MAX_VALUES {
            return Err(error(source, offset, "JSON value limit exceeded"));
        }
        if BUILD && let Some(node) = node {
            let id = nodes.len() as i64;
            nodes.push(node);
            match frames.last_mut() {
                Some(Frame::Array(children)) => children.push(id),
                Some(Frame::Object { members, key, .. }) => {
                    members.put(key.take().expect("object value key").into_owned(), id);
                }
                None => {}
                Some(Frame::Keys(_) | Frame::Count) => unreachable!("document build frame"),
            }
        }
    }
    Ok((Shape { values, depth }, nodes))
}
