//! 保存 UTF-8 原文、字节范围与行索引。
//! 诊断使用原始文件的一基行号和 Unicode 标量列，不用提取后代码的位置。

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// 所属 Source 在本次加载结果中的索引。
    pub source: usize,
    /// 原始 UTF-8 字节范围的起点，终点不包含在范围内。
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn through(self, end: Self) -> Self {
        Self {
            end: end.end,
            ..self
        }
    }
}

#[derive(Clone, Debug)]
pub struct Source {
    pub id: usize,
    pub path: PathBuf,
    pub text: String,
    pub comments: Vec<Span>,
    lines: Vec<usize>,
}

impl Source {
    pub fn new(id: usize, path: impl Into<PathBuf>, text: String) -> Self {
        let mut lines = vec![0];
        let bytes = text.as_bytes();
        for (offset, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' || (*byte == b'\r' && bytes.get(offset + 1) != Some(&b'\n')) {
                lines.push(offset + 1);
            }
        }
        Self {
            id,
            path: path.into(),
            text,
            comments: Vec::new(),
            lines,
        }
    }

    pub fn span(&self, start: usize, end: usize) -> Span {
        Span {
            source: self.id,
            start,
            end,
        }
    }

    pub fn position(&self, offset: usize) -> (usize, usize) {
        // 字节偏移用于切片，显示列数按字符计算，二者不能直接互换。
        let line = self.lines.partition_point(|start| *start <= offset) - 1;
        (
            line + 1,
            self.text[self.lines[line]..offset].chars().count() + 1,
        )
    }

    /// 编辑器协议使用 UTF-16 列；复用原文行索引，避免中文和表情导致跳转偏移。
    pub fn editor_position(&self, offset: usize) -> (usize, usize) {
        let line = self.lines.partition_point(|start| *start <= offset) - 1;
        (
            line,
            self.text[self.lines[line]..offset].encode_utf16().count(),
        )
    }
}
