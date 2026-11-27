//! 动态 Json 直接嵌入已验证原文；其他值仍由 Serde 写入同一缓冲区和资源预算。

use super::*;
use crate::wire::output::Budget;

// 响应外层固定；只把 data 交给 Serde，并按原来的深度、值数和字节限制计数。
pub fn response_body(
    write: impl FnOnce(&mut Writer) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let mut output = Writer::new();
    output.budget = Budget {
        depth: 1,
        values: 3,
        maximum_depth: 1,
    };
    output.bytes(b"{\"code\":0,\"message\":\"ok\",\"data\":")?;
    write(&mut output)?;
    output.bytes(b"}")?;
    Ok(output.output.bytes)
}

pub fn response_text(
    write: impl FnOnce(&mut Writer) -> Result<(), String>,
) -> Result<String, String> {
    response_body(write).map(|bytes| String::from_utf8(bytes).expect("JSON output is UTF-8"))
}

pub struct Writer {
    output: Output,
    budget: Budget,
}

impl Writer {
    pub(super) fn new() -> Self {
        Self {
            output: Output {
                bytes: Vec::with_capacity(128),
            },
            budget: Budget {
                depth: 0,
                values: 0,
                maximum_depth: 0,
            },
        }
    }

    pub fn value(&mut self, value: &(impl serde::Serialize + ?Sized)) -> Result<(), String> {
        self.budget.value().map_err(|error| error.to_string())?;
        value
            .serialize(&mut serde_json::Serializer::with_formatter(
                &mut self.output,
                &mut self.budget,
            ))
            .map_err(|error| error.to_string())
    }

    pub fn json(&mut self, value: &Json) -> Result<(), String> {
        self.raw(value.as_str(), value.shape())
    }

    pub(super) fn raw(&mut self, raw: &str, shape: Shape) -> Result<(), String> {
        self.budget.values += shape.values;
        self.budget.maximum_depth = self
            .budget
            .maximum_depth
            .max(self.budget.depth + shape.depth);
        if self.budget.values > MAX_VALUES {
            return Err("JSON value limit exceeded".into());
        }
        if self.budget.maximum_depth > MAX_DEPTH {
            return Err("JSON nesting exceeds configured limit".into());
        }
        self.bytes(raw.trim_ascii().as_bytes())
    }

    pub fn array(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.container(b'[', b']', body)
    }

    pub fn object(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.container(b'{', b'}', body)
    }

    fn container(
        &mut self,
        open: u8,
        close: u8,
        body: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.budget
            .value()
            .and_then(|()| self.budget.open())
            .map_err(|error| error.to_string())?;
        self.bytes(&[open])?;
        body(self)?;
        self.budget.depth -= 1;
        self.bytes(&[close])
    }

    pub fn element(
        &mut self,
        first: bool,
        body: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        if !first {
            self.bytes(b",")?;
        }
        body(self)
    }

    pub fn field(
        &mut self,
        name: &str,
        first: bool,
        body: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        if !first {
            self.bytes(b",")?;
        }
        serde_json::to_writer(&mut self.output, name).map_err(|error| error.to_string())?;
        self.bytes(b":")?;
        body(self)
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.output
            .write_all(bytes)
            .map_err(|error| error.to_string())
    }

    pub(super) fn finish(self) -> Json {
        Json {
            raw: String::from_utf8(self.output.bytes).expect("JSON output is UTF-8"),
            shape: Some(Shape {
                values: self.budget.values,
                depth: self.budget.maximum_depth,
            }),
        }
    }
}
