//! 文件流仅按需读取；编译器禁止同步流跨挂起或任务，不复制文件或缓存来源。
//! 内部共享值可由 Rust 移交，使同一 choice 的错误分支仍可从 blocking 返回。
use super::{Bytes, File, closed, io, read_limit};
use std::{
    fmt,
    sync::{Arc, Mutex},
};

pub struct Stream<T> {
    source: Arc<Mutex<Chunks>>,
    convert: fn(io::Result<Bytes>) -> T,
}

impl<T> Clone for Stream<T> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            convert: self.convert,
        }
    }
}

impl<T> fmt::Debug for Stream<T> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Stream")
    }
}

impl<T> Stream<T> {
    pub fn next(&self) -> Option<T> {
        // 释放内部借用后才转换/交付元素，业务处理可以使用同一个文件的别名。
        let next = self.source.lock().unwrap().next();
        next.map(self.convert)
    }

    pub fn close(&self) {
        self.source.lock().unwrap().file = None;
    }

    pub fn close_on_drop(&self) -> CloseOnDrop<'_, T> {
        CloseOnDrop(self)
    }
}

pub struct CloseOnDrop<'a, T>(&'a Stream<T>);
impl<T> Drop for CloseOnDrop<'_, T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl File {
    pub fn chunks<T>(
        &self,
        limit: i64,
        convert: fn(io::Result<Bytes>) -> T,
    ) -> io::Result<Stream<T>> {
        let limit = read_limit(limit)?;
        if self.lock()?.is_none() {
            return Err(closed());
        }
        Ok(Stream {
            source: Arc::new(Mutex::new(Chunks {
                file: Some(self.clone()),
                limit,
            })),
            convert,
        })
    }
}

struct Chunks {
    file: Option<File>,
    limit: usize,
}

impl Iterator for Chunks {
    type Item = io::Result<Bytes>;
    fn next(&mut self) -> Option<Self::Item> {
        match self.file.as_ref()?.read_chunk(self.limit) {
            Ok(Some(bytes)) => Some(Ok(bytes)),
            Ok(None) => {
                self.file = None;
                None
            }
            Err(error) => {
                // 终止错误只交付一次；同时释放生产者持有的文件别名。
                self.file = None;
                Some(Err(error))
            }
        }
    }
}
