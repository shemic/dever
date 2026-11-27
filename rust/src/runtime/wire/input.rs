//! 为已知结构的大输入在 Serde 解码时计数；不另行解析 JSON 或建立动态值。
//! 沿用旧版 Serde 适配，补齐无法静态证明的深度；字段仍由具名 codec 检查。

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor,
};

// 大输入才需要逐值计数，保持此边界以免预算解码器膨胀普通请求的入口代码。
#[inline(never)]
pub(super) fn decode<Value: DeserializeOwned>(input: &str) -> Result<Value, serde_json::Error> {
    let mut decoder = serde_json::Deserializer::from_str(input);
    let mut remaining = Limits {
        values: super::MAX_VALUES,
        depth: 0,
    };
    let value = Value::deserialize(Budget {
        value: &mut decoder,
        remaining: &mut remaining,
    })?;
    decoder.end()?;
    Ok(value)
}

struct Budget<'count, Value> {
    value: Value,
    remaining: &'count mut Limits,
}

struct Limits {
    values: usize,
    depth: usize,
}

impl<Value> Budget<'_, Value> {
    fn take<Error: de::Error>(&mut self) -> Result<(), Error> {
        if self.remaining.values == 0 {
            return Err(Error::custom("JSON value limit exceeded"));
        }
        self.remaining.values -= 1;
        Ok(())
    }

    fn open<Error: de::Error>(&mut self) -> Result<(), Error> {
        self.take()?;
        if self.remaining.depth == super::MAX_DEPTH {
            return Err(Error::custom("JSON nesting exceeds configured limit"));
        }
        self.remaining.depth += 1;
        Ok(())
    }
}

macro_rules! deserialize {
    ($($method:ident($($argument:ident: $kind:ty),*);)*) => {
        $(fn $method<View: Visitor<'input>>(self, $($argument: $kind,)* visitor: View) -> Result<View::Value, Self::Error> {
            self.value.$method($($argument,)* Budget { value: visitor, remaining: self.remaining })
        })*
    };
}

impl<'input, Decoder: Deserializer<'input>> Deserializer<'input> for Budget<'_, Decoder> {
    type Error = Decoder::Error;

    // 保留 Serde 各类型的解码入口，尤其不能把 Float 解码改成动态数字转换。
    deserialize! {
        deserialize_any(); deserialize_bool();
        deserialize_i8(); deserialize_i16(); deserialize_i32(); deserialize_i64(); deserialize_i128();
        deserialize_u8(); deserialize_u16(); deserialize_u32(); deserialize_u64(); deserialize_u128();
        deserialize_f32(); deserialize_f64(); deserialize_char(); deserialize_str(); deserialize_string();
        deserialize_bytes(); deserialize_byte_buf(); deserialize_option(); deserialize_unit();
        deserialize_unit_struct(name: &'static str);
        deserialize_newtype_struct(name: &'static str);
        deserialize_seq(); deserialize_tuple(length: usize);
        deserialize_tuple_struct(name: &'static str, length: usize);
        deserialize_map(); deserialize_struct(name: &'static str, fields: &'static [&'static str]);
        deserialize_enum(name: &'static str, variants: &'static [&'static str]);
        deserialize_identifier(); deserialize_ignored_any();
    }

    fn is_human_readable(&self) -> bool {
        self.value.is_human_readable()
    }
}

macro_rules! scalar {
    ($($method:ident($($argument:ident: $kind:ty),*);)*) => {
        $(fn $method<Error: de::Error>(mut self, $($argument: $kind),*) -> Result<Self::Value, Error> {
            self.take()?;
            self.value.$method($($argument),*)
        })*
    };
}

impl<'input, View: Visitor<'input>> Visitor<'input> for Budget<'_, View> {
    type Value = View::Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.expecting(formatter)
    }

    scalar! {
        visit_bool(value: bool);
        visit_i8(value: i8); visit_i16(value: i16); visit_i32(value: i32); visit_i64(value: i64); visit_i128(value: i128);
        visit_u8(value: u8); visit_u16(value: u16); visit_u32(value: u32); visit_u64(value: u64); visit_u128(value: u128);
        visit_f32(value: f32); visit_f64(value: f64); visit_char(value: char);
        visit_str(value: &str); visit_borrowed_str(value: &'input str); visit_string(value: String);
        visit_bytes(value: &[u8]); visit_borrowed_bytes(value: &'input [u8]); visit_byte_buf(value: Vec<u8>);
        visit_none(); visit_unit();
    }

    // Some 和 newtype 是 Rust 的包装，不额外占一个 JSON 值。
    fn visit_some<Decoder: Deserializer<'input>>(
        self,
        decoder: Decoder,
    ) -> Result<Self::Value, Decoder::Error> {
        self.value.visit_some(Budget {
            value: decoder,
            remaining: self.remaining,
        })
    }

    fn visit_newtype_struct<Decoder: Deserializer<'input>>(
        self,
        decoder: Decoder,
    ) -> Result<Self::Value, Decoder::Error> {
        self.value.visit_newtype_struct(Budget {
            value: decoder,
            remaining: self.remaining,
        })
    }

    fn visit_seq<Access: SeqAccess<'input>>(
        mut self,
        access: Access,
    ) -> Result<Self::Value, Access::Error> {
        self.open()?;
        let result = self.value.visit_seq(Budget {
            value: access,
            remaining: self.remaining,
        });
        self.remaining.depth -= 1;
        result
    }

    fn visit_map<Access: MapAccess<'input>>(
        mut self,
        access: Access,
    ) -> Result<Self::Value, Access::Error> {
        self.open()?;
        let result = self.value.visit_map(Budget {
            value: access,
            remaining: self.remaining,
        });
        self.remaining.depth -= 1;
        result
    }
}

impl<'input, Seed: DeserializeSeed<'input>> DeserializeSeed<'input> for Budget<'_, Seed> {
    type Value = Seed::Value;

    fn deserialize<Decoder: Deserializer<'input>>(
        self,
        decoder: Decoder,
    ) -> Result<Self::Value, Decoder::Error> {
        self.value.deserialize(Budget {
            value: decoder,
            remaining: self.remaining,
        })
    }
}

impl<'input, Access: SeqAccess<'input>> SeqAccess<'input> for Budget<'_, Access> {
    type Error = Access::Error;

    fn next_element_seed<Seed: DeserializeSeed<'input>>(
        &mut self,
        seed: Seed,
    ) -> Result<Option<Seed::Value>, Self::Error> {
        self.value.next_element_seed(Budget {
            value: seed,
            remaining: self.remaining,
        })
    }

    fn size_hint(&self) -> Option<usize> {
        self.value.size_hint()
    }
}

impl<'input, Access: MapAccess<'input>> MapAccess<'input> for Budget<'_, Access> {
    type Error = Access::Error;

    // 对象字段名不属于 JSON 值预算，重复字段检查仍由 Serde derive 完成。
    fn next_key_seed<Seed: DeserializeSeed<'input>>(
        &mut self,
        seed: Seed,
    ) -> Result<Option<Seed::Value>, Self::Error> {
        self.value.next_key_seed(seed)
    }

    fn next_value_seed<Seed: DeserializeSeed<'input>>(
        &mut self,
        seed: Seed,
    ) -> Result<Seed::Value, Self::Error> {
        self.value.next_value_seed(Budget {
            value: seed,
            remaining: self.remaining,
        })
    }

    fn size_hint(&self) -> Option<usize> {
        self.value.size_hint()
    }
}
