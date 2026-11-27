//! 静态 ELF 使用密封 memfd；动态 ELF 与依赖放在入口拥有的私有临时目录。
use crate::task::Scope;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Image {
    pub key: &'static str,
    pub executable: &'static [u8],
    pub loader: Option<(u64, usize, &'static [u8])>,
    pub libraries: &'static [(&'static str, &'static [u8])],
    pub resources: Option<&'static [u8]>,
    pub arguments: &'static [&'static str],
    pub python_home: Option<&'static str>,
}

pub struct Executable {
    pub(crate) path: PathBuf,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) python_home: Option<PathBuf>,
    _file: Option<File>,
    directory: Option<tempfile::TempDir>,
}

impl From<&Path> for Executable {
    fn from(path: &Path) -> Self {
        Self {
            path: path.into(),
            arguments: Vec::new(),
            python_home: None,
            _file: None,
            directory: None,
        }
    }
}

pub(crate) type Images = tokio::sync::Mutex<BTreeMap<&'static str, Arc<Executable>>>;

impl Image {
    pub async fn prepare(&'static self, scope: &Scope) -> io::Result<Arc<Executable>> {
        let mut images = scope.images().lock().await;
        if let Some(image) = images.get(self.key) {
            return Ok(image.clone());
        }
        // 解包是阻塞 I/O；复用 Scope 的有界 worker，取消时也等待资源析构。
        let image = scope
            .parallel(|| self.materialize())
            .await
            .map_err(|error| io::Error::other(format!("image preparation: {error:?}")))??;
        let image = Arc::new(image);
        images.insert(self.key, image.clone());
        Ok(image)
    }

    fn materialize(&self) -> io::Result<Executable> {
        if self.loader.is_none() && self.resources.is_none() {
            let file = image(self.executable)?;
            return Ok(Executable {
                path: format!("/proc/self/fd/{}", file.as_raw_fd()).into(),
                arguments: Vec::new(),
                python_home: None,
                _file: Some(file),
                directory: None,
            });
        }
        let directory = tempfile::Builder::new()
            .prefix("dever-external-")
            .tempdir()?;
        // ELF 解释器使用绝对路径，子进程改变工作目录后仍指向同一份资源。
        let root = directory.path().canonicalize()?;
        let executable = root.join("program");
        let library = root.join("lib");
        fs::create_dir(&library)?;
        for (name, bytes) in self.libraries {
            fs::write(library.join(name), bytes)?;
        }
        if let Some(bytes) = self.resources {
            tar::Archive::new(flate2::read::GzDecoder::new(bytes)).unpack(&root)?;
        }
        fs::write(&executable, self.executable)?;
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700))?;
        let mut arguments = Vec::new();
        if let Some((offset, capacity, bytes)) = self.loader {
            let path = root.join("loader");
            fs::write(&path, bytes)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            let path = path.as_os_str().as_bytes();
            if path.len() >= capacity {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "external loader path exceeds ELF interpreter capacity",
                ));
            }
            let file = fs::OpenOptions::new().write(true).open(&executable)?;
            file.write_all_at(path, offset)?;
            file.write_all_at(&[0], offset + path.len() as u64)?;
        }
        arguments.extend(
            self.arguments
                .iter()
                .map(|argument| root.join(argument).into_os_string()),
        );
        Ok(Executable {
            path: executable,
            arguments,
            python_home: self.python_home.map(|path| root.join(path)),
            _file: None,
            directory: Some(directory),
        })
    }
}

pub(crate) async fn close(images: BTreeMap<&'static str, Arc<Executable>>) -> Vec<io::Error> {
    tokio::task::spawn_blocking(move || {
        let mut errors = Vec::new();
        for (_, image) in images {
            match Arc::try_unwrap(image) {
                Ok(image) => {
                    if let Some(directory) = image.directory
                        && let Err(error) = directory.close()
                    {
                        errors.push(error);
                    }
                }
                Err(_) => errors.push(io::Error::other(
                    "external image still in use after entry cleanup",
                )),
            }
        }
        errors
    })
    .await
    .unwrap_or_else(|error| vec![io::Error::other(error)])
}

pub fn image(bytes: &[u8]) -> io::Result<File> {
    let mut file = File::from(memfd_create(
        "dever-command",
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?);
    file.write_all(bytes)?;
    fcntl_add_seals(
        &file,
        SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK | SealFlags::SEAL,
    )?;
    Ok(file)
}
