//! 配置在启动绑定；存储位置不接受请求参数，租户目录仅来自已验证身份。
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub directory: PathBuf,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    pub total_bytes: u64,
    pub file_bytes: u64,
    pub field_bytes: u64,
    pub parts: usize,
    pub fields: usize,
    pub header_bytes: usize,
    pub filename_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            total_bytes: 67_108_864,
            file_bytes: 33_554_432,
            field_bytes: 65_536,
            parts: 32,
            fields: 16,
            header_bytes: 8192,
            filename_bytes: 255,
        }
    }
}
impl Config {
    pub(super) fn destination(&self, tenant: Option<i64>) -> PathBuf {
        match tenant {
            Some(id) => self.directory.join("tenant").join(id.to_string()),
            None => self.directory.join("global"),
        }
    }
    pub fn bind(&mut self, configuration: &Path) -> Result<(), String> {
        self.directory = configuration
            .parent()
            .ok_or("configuration has no directory")?
            .join(&self.directory)
            .canonicalize()
            .map_err(|e| format!("upload directory: {e}"))?;
        if !self.directory.is_dir() {
            return Err("upload directory must be a directory".into());
        }
        let l = &self.limits;
        if !(1..=1_073_741_824).contains(&l.total_bytes)
            || !(1..=l.total_bytes).contains(&l.file_bytes)
            || !(1..=1_048_576).contains(&l.field_bytes)
            || !(1..=256).contains(&l.parts)
            || !(1..=l.parts).contains(&l.fields)
            || !(1..=65_536).contains(&l.header_bytes)
            || !(1..=1024).contains(&l.filename_bytes)
        {
            return Err("invalid upload limits".into());
        }
        Ok(())
    }
}
