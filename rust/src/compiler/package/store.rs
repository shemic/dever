//! 按摘要缓存 ZIP；下载仅发生在显式依赖命令中，普通编译只读且必须命中。
use super::*;
use std::{
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    time::Duration,
};

pub(super) struct Store {
    pub(super) root: PathBuf,
}
impl Store {
    pub fn user() -> Result<Self> {
        Ok(Self {
            root: crate::compiler::home()?.join("packages"),
        })
    }
    pub fn get(&self, package: &Package) -> Result<Option<Vec<u8>>> {
        let file = match fs::File::open(self.root.join(&package.sha256)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let mut bytes = Vec::new();
        file.take(package.bytes + 1).read_to_end(&mut bytes)?;
        verify(&bytes, &package.sha256, package.bytes)?;
        Ok(Some(bytes))
    }
    pub fn put(&self, bytes: &[u8]) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        let mut staged = tempfile::NamedTempFile::new_in(&self.root)?;
        staged.write_all(bytes)?;
        staged.as_file().sync_all()?;
        let path = self.root.join(digest(bytes));
        match staged.persist_noclobber(&path) {
            Ok(_) => Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(path)? != bytes {
                    return Err("Package cache digest collision or corrupt existing file".into());
                }
                Ok(())
            }
            Err(error) => Err(error.into()),
        }
    }
}
pub(super) fn verify(bytes: &[u8], sha256: &str, expected: u64) -> Result<()> {
    if bytes.len() as u64 != expected || digest(bytes) != sha256 {
        return Err("Package archive size or SHA-256 mismatch".into());
    }
    Ok(())
}
pub(super) struct Registry {
    origin: url::Url,
    pub(super) client: ureq::Agent,
}
impl Registry {
    pub fn new(origin: &str) -> Result<Self> {
        let origin = origin.parse::<url::Url>()?;
        if origin.scheme() != "https"
            || origin.host_str().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.path() != "/"
        {
            return Err("Package registry requires an HTTPS origin without credentials".into());
        }
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(30)))
            .build();
        Ok(Self {
            origin,
            client: ureq::Agent::new_with_config(config),
        })
    }
    pub fn get(&self, path: &str, limit: u64) -> Result<Vec<u8>> {
        let url = self.origin.join(path)?;
        let mut response = self.client.get(url.as_str()).call()?;
        if response.status().as_u16() != 200 {
            return Err("Package registry requires HTTP 200".into());
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit + 1)
            .read_to_vec()?;
        if bytes.len() as u64 > limit {
            return Err("Package registry response exceeds its byte budget".into());
        }
        Ok(bytes)
    }
}

impl Store {
    /// 保存真实可导航源码；缓存目录存在时核对内容，不覆盖被修改的文件。
    pub fn materialize(&self, package: &Package, files: &Files) -> Result<PathBuf> {
        let directory = self.root.join(format!("{}.unpacked", package.sha256));
        match fs::symlink_metadata(&directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match publish_directory(
                    files.iter().map(|(path, file)| (path.as_str(), file)),
                    &directory,
                ) {
                    Ok(()) => return Ok(directory),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        // 并行构建可能刚发布同一摘要；核对胜出的目录，不能覆盖另一份缓存。
        if !fs::symlink_metadata(&directory)?.is_dir() {
            return Err("Package extracted cache is not a directory".into());
        }
        for (path, file) in files {
            let mut current = directory.clone();
            for part in Path::new(path).components() {
                current.push(part);
                if fs::symlink_metadata(&current)?.file_type().is_symlink() {
                    return Err("Package extracted cache contains a symlink".into());
                }
            }
            if fs::read(directory.join(path))? != file.bytes
                || (fs::metadata(directory.join(path))?.permissions().mode() & 0o111 != 0)
                    != file.executable
            {
                return Err("Package extracted cache was modified".into());
            }
        }
        Ok(directory)
    }
}
pub(super) fn publish_directory<'a>(
    files: impl Iterator<Item = (&'a str, &'a File)>,
    output: &Path,
) -> io::Result<()> {
    let parent = output
        .parent()
        .ok_or_else(|| io::Error::other("Package output requires a parent"))?;
    let temporary = tempfile::Builder::new()
        .prefix(".dever-package-")
        .tempdir_in(parent)?;
    for (relative, asset) in files {
        let destination = temporary.path().join(relative);
        fs::create_dir_all(destination.parent().unwrap())?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        file.write_all(&asset.bytes)?;
        file.set_permissions(fs::Permissions::from_mode(if asset.executable {
            0o700
        } else {
            0o600
        }))?;
        file.sync_all()?;
    }
    rustix::fs::renameat_with(
        rustix::fs::CWD,
        temporary.path(),
        rustix::fs::CWD,
        output,
        rustix::fs::RenameFlags::NOREPLACE,
    )?;
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}
