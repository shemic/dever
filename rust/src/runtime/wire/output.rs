//! Serde 写出时实施结构和字节预算，不重新解析已编码 JSON。

use super::{MAX_BYTES, MAX_DEPTH, MAX_VALUES};
use serde_json::ser::{CompactFormatter, Formatter};
use std::io::{self, Write};

pub(crate) struct Output {
    pub(crate) bytes: Vec<u8>,
}

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }
    // 缓冲区整段写入或失败，Serde 写字段时无需经过通用短写循环。
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_BYTES - self.bytes.len() {
            return Err(io::Error::other("JSON exceeds 16 MiB"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) struct Budget {
    pub(crate) depth: usize,
    pub(crate) values: usize,
    pub(crate) maximum_depth: usize,
}

impl Budget {
    pub(crate) fn open(&mut self) -> io::Result<()> {
        if self.depth == MAX_DEPTH {
            return Err(io::Error::other("JSON nesting exceeds configured limit"));
        }
        self.depth += 1;
        self.maximum_depth = self.maximum_depth.max(self.depth);
        Ok(())
    }
    pub(crate) fn value(&mut self) -> io::Result<()> {
        if self.values == MAX_VALUES {
            return Err(io::Error::other("JSON value limit exceeded"));
        }
        self.values += 1;
        Ok(())
    }
}

impl Formatter for &mut Budget {
    fn begin_array<W: Write + ?Sized>(&mut self, output: &mut W) -> io::Result<()> {
        self.open()?;
        CompactFormatter.begin_array(output)
    }
    fn end_array<W: Write + ?Sized>(&mut self, output: &mut W) -> io::Result<()> {
        self.depth -= 1;
        CompactFormatter.end_array(output)
    }
    fn begin_array_value<W: Write + ?Sized>(
        &mut self,
        output: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.value()?;
        CompactFormatter.begin_array_value(output, first)
    }
    fn begin_object<W: Write + ?Sized>(&mut self, output: &mut W) -> io::Result<()> {
        self.open()?;
        CompactFormatter.begin_object(output)
    }
    fn end_object<W: Write + ?Sized>(&mut self, output: &mut W) -> io::Result<()> {
        self.depth -= 1;
        CompactFormatter.end_object(output)
    }
    fn begin_object_value<W: Write + ?Sized>(&mut self, output: &mut W) -> io::Result<()> {
        self.value()?;
        CompactFormatter.begin_object_value(output)
    }
}

pub(super) fn shaped<Value: serde::Serialize + ?Sized>(
    value: &Value,
) -> Result<(String, super::document::Shape), String> {
    let mut output = Output {
        bytes: Vec::with_capacity(128),
    };
    let mut budget = Budget {
        depth: 0,
        values: 1,
        maximum_depth: 0,
    };
    value
        .serialize(&mut serde_json::Serializer::with_formatter(
            &mut output,
            &mut budget,
        ))
        .map_err(|error| error.to_string())?;
    Ok((
        String::from_utf8(output.bytes).expect("Serde emits UTF-8"),
        super::document::Shape {
            values: budget.values,
            depth: budget.maximum_depth,
        },
    ))
}
