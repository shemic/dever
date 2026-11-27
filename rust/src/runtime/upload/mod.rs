//! multipart 使用 multer；Upload 持有临时文件，失败、取消和未交付结果均按所有权回收。
mod config;
mod multipart;
#[cfg(feature = "stored-bytes")]
mod staged;
use crate::{task::Scope, value::uuid::Uuid};
pub use config::Config;
pub use multipart::read;
#[cfg(feature = "stored-bytes")]
pub(crate) use staged::Pending;
use std::{io, path::PathBuf};
use tempfile::{NamedTempFile, TempPath};

#[derive(Debug)]
pub struct Upload {
    file: NamedTempFile,
    directory: PathBuf,
    pub filename: String,
    pub content_type: String,
    pub size: i64,
}

impl Upload {
    pub async fn put(self, scope: &Scope) -> io::Result<Uuid> {
        // 已启动的磁盘工作归 Scope；取消交付时 TempPath 删除已落盘但未交付的文件。
        let (path, key) = scope
            .parallel(move || {
                let key = new_key()?;
                Ok::<_, io::Error>((publish(self.file, &self.directory, key)?, key))
            })
            .await
            .map_err(|e| io::Error::other(format!("upload worker: {e:?}")))??;
        path.keep().map_err(|e| e.error)?;
        Ok(key)
    }
}

pub struct Multipart {
    pub upload: Upload,
    pub fields: Vec<(String, String)>,
}

impl Multipart {
    pub fn fields<T: serde::de::DeserializeOwned>(&self) -> Result<T, crate::api::Error> {
        let fields = serde_urlencoded::to_string(&self.fields)
            .map_err(|e| crate::api::Error::invalid(e.to_string()))?;
        serde_urlencoded::from_str(&fields)
            .map_err(|_| crate::api::Error::invalid("invalid multipart fields"))
    }
}

fn new_key() -> io::Result<Uuid> {
    let mut bytes = [0; 16];
    getrandom::getrandom(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(uuid::Builder::from_random_bytes(bytes).into_uuid().into())
}
fn publish(file: NamedTempFile, directory: &std::path::Path, key: Uuid) -> io::Result<TempPath> {
    file.as_file().sync_all()?;
    let path = directory.join(key.to_string());
    file.persist_noclobber(&path).map_err(|e| e.error)?;
    Ok(TempPath::from_path(path))
}
