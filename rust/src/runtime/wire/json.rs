//! 不透明 Json 保留原文与已验证预算；字段读取不建整棵文档，组合不重新解析子树。

mod output;
mod property;
pub use output::{Writer, response_body, response_text};

use super::{
    MAX_DEPTH, MAX_VALUES,
    document::{self, Shape},
    output::Output,
};
use crate::collection::Map;
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}

#[derive(Clone, Debug)]
pub struct Json {
    raw: String,
    shape: Option<Shape>,
}

impl PartialEq for Json {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw
    }
}
impl Eq for Json {}

impl<'de> serde::Deserialize<'de> for Json {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        // 生成入口使用 decode_dynamic，typed decode 则持有已验证的 Json。
        let raw: Box<serde_json::value::RawValue> = serde::Deserialize::deserialize(decoder)?;
        Ok(Self {
            raw: Box::<str>::from(raw).into(),
            shape: None,
        })
    }
}

impl Json {
    /// 编译器已用同一 JSON 校验器验证的字面量；生成程序不再逐次解析。
    #[doc(hidden)]
    pub fn compiled_literal(raw: &str, values: usize, depth: usize) -> Self {
        Self {
            raw: raw.to_owned(),
            shape: Some(Shape { values, depth }),
        }
    }

    #[doc(hidden)]
    pub fn literal_shape(&self) -> (usize, usize) {
        let shape = self.shape();
        (shape.values, shape.depth)
    }

    pub fn encode(value: &(impl serde::Serialize + ?Sized)) -> Result<Self, String> {
        let (raw, shape) = super::output::shaped(value)?;
        Ok(Self {
            raw,
            shape: Some(shape),
        })
    }

    pub fn from_text(raw: String) -> Result<Self, String> {
        let shape = document::shape(&raw).map_err(|error| error.to_string())?;
        Ok(Self {
            raw,
            shape: Some(shape),
        })
    }

    pub fn is_empty_object(&self) -> bool {
        // 原文已验证，只看左花括号后的首个非空白字符，无需解析字段或子树。
        self.raw
            .trim_ascii_start()
            .strip_prefix('{')
            .is_some_and(|body| body.trim_ascii_start().starts_with('}'))
    }

    pub fn document(&self) -> Result<(i64, Vec<document::Value>), document::ParseError> {
        document::parse(&self.raw)
    }

    pub fn kind(&self) -> Kind {
        // Json 已经验证，只需看第一个非空白字节。
        match self.raw.trim_ascii_start().as_bytes()[0] {
            b'n' => Kind::Null,
            b't' | b'f' => Kind::Boolean,
            b'"' => Kind::String,
            b'[' => Kind::Array,
            b'{' => Kind::Object,
            _ => Kind::Number,
        }
    }

    pub fn as_str(&self) -> &str {
        &self.raw
    }
    pub fn into_text(self) -> String {
        self.raw
    }

    pub fn as_text(&self) -> Result<String, String> {
        serde_json::from_str(&self.raw).map_err(|error| error.to_string())
    }

    pub fn as_integer(&self) -> Result<i64, String> {
        serde_json::from_str(&self.raw).map_err(|error| error.to_string())
    }

    pub fn decode<Value: serde::de::DeserializeOwned>(
        &self,
        sensitive: bool,
    ) -> Result<Value, String> {
        // Json 已保证语法及资源预算；这里只执行目标 type 的字段和范围合同。
        serde_json::from_str(&self.raw).map_err(|error| super::decode_error(error, sensitive))
    }

    fn shape(&self) -> Shape {
        self.shape
            .unwrap_or_else(|| document::trusted_shape(&self.raw))
    }

    pub fn encode_with(
        body: impl FnOnce(&mut Writer) -> Result<(), String>,
    ) -> Result<Self, String> {
        let mut output = Writer::new();
        body(&mut output)?;
        Ok(output.finish())
    }

    pub fn string(value: &str) -> Result<Self, String> {
        Self::scalar(value)
    }
    pub fn integer(value: i64) -> Result<Self, String> {
        Self::scalar(&value)
    }
    pub fn boolean(value: bool) -> Result<Self, String> {
        Self::scalar(&value)
    }
    pub fn null() -> Self {
        Self {
            raw: "null".into(),
            shape: Some(Shape {
                values: 1,
                depth: 0,
            }),
        }
    }

    fn scalar(value: &(impl serde::Serialize + ?Sized)) -> Result<Self, String> {
        let mut output = Output {
            bytes: Vec::with_capacity(128),
        };
        serde_json::to_writer(&mut output, value).map_err(|error| error.to_string())?;
        Ok(Self {
            raw: String::from_utf8(output.bytes).expect("Serde emits UTF-8"),
            shape: Some(Shape {
                values: 1,
                depth: 0,
            }),
        })
    }

    pub fn array(values: &[Self]) -> Result<Self, String> {
        Self::encode_with(|output| {
            output.array(|output| {
                for (index, value) in values.iter().enumerate() {
                    output.element(index == 0, |output| output.json(value))?;
                }
                Ok(())
            })
        })
    }

    pub fn object(fields: &Map<String, Self>) -> Result<Self, String> {
        Self::encode_with(|output| {
            output.object(|output| {
                for (index, (name, value)) in fields.iter().enumerate() {
                    output.field(name, index == 0, |output| output.json(value))?;
                }
                Ok(())
            })
        })
    }
}
