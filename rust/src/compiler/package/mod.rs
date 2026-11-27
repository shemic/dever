//! Dever 只定义组件合同；版本求解、HTTPS、ZIP 和临时文件直接使用成熟库。
mod archive;
mod command;
mod config;
mod load;
mod resolve;
mod store;
pub use command::execute;
pub(crate) use load::sources;
use node_semver::{Range, Version};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Debug)]
struct File {
    bytes: Vec<u8>,
    executable: bool,
}
type Files = BTreeMap<String, File>;
const ARCHIVE_LIMIT: u64 = 64 * 1024 * 1024;
const EXPANDED_LIMIT: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
    version: String,
    sha256: String,
    bytes: u64,
    manifest_sha256: String,
    dependencies: BTreeMap<String, String>,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lock {
    pub(crate) format: String,
    pub(crate) registry: String,
    pub(crate) roots: BTreeMap<String, String>,
    packages: Vec<Package>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) external: BTreeMap<String, super::external::NativeLock>,
}

pub(crate) fn read_lock(root: &Path) -> Result<Lock> {
    let lock = match optional(&root.join("dever.lock"))? {
        Some(bytes) => decode(&bytes)?,
        None => Lock {
            format: "dever-lock-1".into(),
            registry: String::new(),
            roots: BTreeMap::new(),
            packages: Vec::new(),
            external: BTreeMap::new(),
        },
    };
    if lock.format != "dever-lock-1" {
        return Err("unsupported dever.lock format".into());
    }
    Ok(lock)
}

/// target 中只保存并发锁；依赖身份始终由 dever.lock 和原生锁文件决定。
pub(crate) fn open_project_lock(root: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(root.join("target"))?;
    fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("target/package.lock"))
}

/// Project 已核对归档与解包内容；这里只定位锁中组件的源码根，不搜索任意祖先目录。
pub(crate) fn source_root(root: &Path, source: &Path, lock: &Lock) -> Result<PathBuf> {
    let store = store::Store::user()?;
    for package in &lock.packages {
        let directory = store
            .root
            .join(format!("{}.unpacked", package.sha256))
            .canonicalize()?;
        if source.starts_with(directory.join("module").join(&package.name)) {
            return Ok(directory);
        }
    }
    if source.starts_with(root) {
        return Ok(root.to_owned());
    }
    Err("external source does not belong to the project or a locked Package".into())
}

pub fn install(root: &Path) -> Result<()> {
    if config::Config::read(root)?.is_some() {
        command::execute("install", root, &[], None)?;
    }
    Ok(())
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    name: String,
    version: String,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    Ok(dever_runtime::wire::decode_dynamic(
        std::str::from_utf8(bytes)?,
        false,
    )?)
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn name(value: &str) -> Result<()> {
    if !crate::syntax::names::snake(value) || value == "dever" {
        return Err("Package names require lower_snake_case and cannot be dever".into());
    }
    Ok(())
}
fn optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}
fn relative(path: &str) -> Result<()> {
    if path.is_empty()
        || path.contains(['\\', ':', '\0'])
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err("Package paths must be nonempty relative paths without traversal".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
