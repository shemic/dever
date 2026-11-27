//! 仅在事务成功路径落盘；磁盘工作失败时撤销本批已发布文件。
use super::*;
use crate::{
    Bytes,
    database::{Error, Kind},
};
use std::io::Write;

#[derive(Default)]
pub(crate) struct Pending {
    files: Vec<(PathBuf, Uuid, Bytes)>,
    size: u64,
}
impl Pending {
    pub(crate) fn stage(
        &mut self,
        config: &Config,
        tenant: Option<i64>,
        body: Bytes,
    ) -> io::Result<Uuid> {
        let size = body.len() as u64;
        if size > config.limits.file_bytes
            || size > config.limits.total_bytes - self.size
            || self.files.len() >= config.limits.parts
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "transaction files exceed upload limits",
            ));
        }
        let key = new_key()?;
        self.files.push((config.destination(tenant), key, body));
        self.size += size;
        Ok(key)
    }
    #[cfg(feature = "job")]
    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
    pub(crate) async fn publish(self, scope: &Scope) -> Result<Vec<TempPath>, Error> {
        if self.files.is_empty() {
            return Ok(Vec::new());
        }
        let paths = scope
            .parallel(move || {
                let mut paths = Vec::with_capacity(self.files.len());
                for (dir, key, body) in self.files {
                    std::fs::create_dir_all(&dir)?;
                    let mut file = NamedTempFile::new_in(&dir)?;
                    file.write_all(&body)?;
                    paths.push(publish(file, &dir, key)?);
                    std::fs::File::open(dir)?.sync_all()?;
                }
                Ok::<_, io::Error>(paths)
            })
            .await
            .map_err(Error::from)?
            .map_err(|e| {
                Error::new(Kind::Database, "could not publish stored bytes").caused_by(e)
            })?;
        // 发出 COMMIT 后连接可能中断；未知提交结果时不得删除可能已有记录引用的文件。
        let mut paths = paths;
        for path in &mut paths {
            path.disable_cleanup(true);
        }
        Ok(paths)
    }
}
