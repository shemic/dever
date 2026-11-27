//! 传输只去除重复元数据；内部索引和调用边仍保留每个具体绑定。

use super::{Location, Symbol};
use serde::{Serialize, Serializer, ser::SerializeSeq};
use std::collections::HashMap;

impl Serialize for Location {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (
            self.file,
            self.start.line,
            self.start.character,
            self.end.line,
            self.end.character,
        )
            .serialize(serializer)
    }
}

#[derive(Serialize)]
struct Instance<'a> {
    id: usize,
    name: &'a str,
    kind: &'a str,
    template: usize,
}

#[derive(Serialize)]
struct Definition<'a> {
    id: usize,
    name: &'a str,
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_name: Option<&'a str>,
    declarations: &'a [Location],
    signatures: &'a [String],
}

pub(super) fn symbols<S: Serializer>(symbols: &[Symbol], serializer: S) -> Result<S::Ok, S::Error> {
    let templates = symbols
        .iter()
        .filter(|symbol| symbol.kind == "template")
        .map(|symbol| (symbol.source_name.as_str(), symbol.id))
        .collect::<HashMap<_, _>>();
    let mut sequence = serializer.serialize_seq(Some(symbols.len()))?;
    for symbol in symbols {
        if symbol.name != symbol.source_name
            && let Some(&template) = templates.get(symbol.source_name.as_str())
        {
            sequence.serialize_element(&Instance {
                id: symbol.id,
                name: &symbol.name,
                kind: symbol.kind,
                template,
            })?;
        } else {
            // 局部查询未包含模板时，实例直接携带完整声明，不产生悬空引用。
            sequence.serialize_element(&Definition {
                id: symbol.id,
                name: &symbol.name,
                kind: symbol.kind,
                source_name: (symbol.name != symbol.source_name)
                    .then_some(symbol.source_name.as_str()),
                declarations: &symbol.declarations,
                signatures: &symbol.signatures,
            })?;
        }
    }
    sequence.end()
}
