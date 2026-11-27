//! 已验证对象只读取目标字段；Serde 负责键转义，数字和子值保留原文。

use super::*;
use serde::{
    Deserializer,
    de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::fmt;

struct Key<'a>(&'a str);
impl<'de> DeserializeSeed<'de> for Key<'_> {
    type Value = bool;
    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<bool, D::Error> {
        decoder.deserialize_str(self)
    }
}
impl<'de> Visitor<'de> for Key<'_> {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object key")
    }
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<bool, E> {
        Ok(value == self.0)
    }
}

impl Json {
    pub fn property(&self, name: &str) -> Result<Option<Self>, String> {
        struct Property<'a>(&'a str);
        impl<'de> Visitor<'de> for Property<'_> {
            type Value = Option<&'de RawValue>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut found = None;
                while let Some(matches) = access.next_key_seed(Key(self.0))? {
                    if matches {
                        found = Some(access.next_value()?);
                    } else {
                        access.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                Ok(found)
            }
        }
        serde_json::Deserializer::from_str(&self.raw)
            .deserialize_map(Property(name))
            .map(|value| {
                value.map(|raw| Json {
                    raw: raw.get().into(),
                    shape: None,
                })
            })
            .map_err(|error| error.to_string())
    }

    pub fn element_value(&self, index: i64) -> Option<Self> {
        let index = usize::try_from(index).ok()?;
        if self.kind() != Kind::Array {
            return None;
        }
        struct Element(usize);
        impl<'de> Visitor<'de> for Element {
            type Value = Option<&'de RawValue>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                for _ in 0..self.0 {
                    if seq.next_element::<IgnoredAny>()?.is_none() {
                        return Ok(None);
                    }
                }
                let found = seq.next_element()?;
                if found.is_some() {
                    while seq.next_element::<IgnoredAny>()?.is_some() {}
                }
                Ok(found)
            }
        }
        serde_json::Deserializer::from_str(&self.raw)
            .deserialize_seq(Element(index))
            .expect("validated JSON array")
            .map(|raw| Self {
                raw: raw.get().into(),
                shape: None,
            })
    }

    pub fn set_property(&self, name: &str, child: &Self) -> Result<Self, String> {
        struct Fields<'a> {
            output: &'a mut Writer,
            name: &'a str,
            child: &'a Json,
        }
        impl<'de> Visitor<'de> for Fields<'_> {
            type Value = ();
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<(), A::Error> {
                let mut replaced = false;
                let mut first = true;
                while let Some(name) = access.next_key_seed(Name)? {
                    if name == self.name {
                        access.next_value::<serde::de::IgnoredAny>()?;
                        self.output
                            .field(&name, first, |output| output.json(self.child))
                            .map_err(serde::de::Error::custom)?;
                        replaced = true;
                    } else {
                        let raw: &RawValue = access.next_value()?;
                        let shape = document::trusted_shape(raw.get());
                        self.output
                            .field(&name, first, |output| output.raw(raw.get(), shape))
                            .map_err(serde::de::Error::custom)?;
                    }
                    first = false;
                }
                if !replaced {
                    self.output
                        .field(self.name, first, |output| output.json(self.child))
                        .map_err(serde::de::Error::custom)?;
                }
                Ok(())
            }
        }
        Self::encode_with(|output| {
            output.object(|output| {
                serde_json::Deserializer::from_str(&self.raw)
                    .deserialize_map(Fields {
                        output,
                        name,
                        child,
                    })
                    .map_err(|error| error.to_string())
            })
        })
    }
}

// 未转义键直接借用输入；转义键才保留 Serde 解码后的内容。
struct Name;
impl<'de> DeserializeSeed<'de> for Name {
    type Value = std::borrow::Cow<'de, str>;
    fn deserialize<D: Deserializer<'de>>(self, decoder: D) -> Result<Self::Value, D::Error> {
        decoder.deserialize_str(self)
    }
}
impl<'de> Visitor<'de> for Name {
    type Value = std::borrow::Cow<'de, str>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object key")
    }
    fn visit_borrowed_str<E: serde::de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
        Ok(value.into())
    }
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
        Ok(value.to_owned().into())
    }
}
