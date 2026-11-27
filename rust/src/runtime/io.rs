//! 文件别名共享游标和关闭状态；文件系统错误在操作边界原样交付。
use crate::Bytes;
pub mod stream;
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    sync::{Arc, Mutex, MutexGuard},
};

#[derive(Clone)]
pub struct File(Arc<Mutex<Option<fs::File>>>);

/// 一次持锁写完一行；直接格式化借用文本，不为追加换行复制内容。
pub fn stdout_line(text: &str) -> io::Result<()> {
    writeln!(io::stdout().lock(), "{text}")
}

/// 原样交付 argv[1..]；非法 UTF-8 不替换、不回显参数。
#[inline]
pub fn arguments() -> Result<Vec<String>, &'static str> {
    std::env::args_os()
        .skip(1)
        .map(std::ffi::OsString::into_string)
        .collect::<Result<_, _>>()
        .map_err(|_| "process argument is not UTF-8")
}

impl std::fmt::Debug for File {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("File")
    }
}

impl File {
    pub fn open(path: &str) -> io::Result<Self> {
        fs::File::open(path).map(Self::new)
    }

    pub fn create(path: &str) -> io::Result<Self> {
        // 保留只创建新文件的合同，不覆盖已有内容。
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .map(Self::new)
    }

    fn new(file: fs::File) -> Self {
        Self(Arc::new(Mutex::new(Some(file))))
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, Option<fs::File>>> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("file lock poisoned"))
    }

    pub fn read(&self, limit: i64) -> io::Result<Option<Bytes>> {
        self.read_chunk(read_limit(limit)?)
    }

    fn read_chunk(&self, limit: usize) -> io::Result<Option<Bytes>> {
        let mut guard = self.lock()?;
        let file = guard.as_mut().ok_or_else(closed)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(limit).map_err(io::Error::other)?;
        bytes.resize(limit, 0);
        let count = file.read(&mut bytes)?;
        bytes.truncate(count);
        Ok((count != 0).then(|| Bytes::from(bytes)))
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        self.lock()?.as_mut().ok_or_else(closed)?.write_all(bytes)
    }

    pub fn close(&self) -> io::Result<()> {
        // 取走句柄撤销所有别名；关闭不承诺 fsync，也不隐式重试失败操作。
        let file = self.lock()?.take().ok_or_else(closed)?;
        drop(file);
        Ok(())
    }
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "file is closed")
}

pub(crate) fn read_limit(limit: i64) -> io::Result<usize> {
    usize::try_from(limit)
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "read limit must be positive"))
}
