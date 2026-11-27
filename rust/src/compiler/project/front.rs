//! 组件拥有前端源码和产物；只有站点挂载的产物进入 HTTP 二进制。

use super::{Project, web};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) enum Front {
    Local(PathBuf),
    Package(PathBuf),
}

#[derive(Clone, Copy)]
pub(crate) enum Mode {
    Build,
    Run,
}

#[derive(Deserialize)]
struct Settings {
    #[serde(default)]
    sites: BTreeMap<String, Site>,
}
#[derive(Deserialize)]
struct Site {
    front: Option<Mount>,
}
#[derive(Deserialize)]
struct Mount {
    component: String,
}

pub(crate) fn build_lock(project: &Project) -> io::Result<Option<File>> {
    if !project
        .fronts
        .iter()
        .any(|front| matches!(front, Front::Local(_)))
    {
        return Ok(None);
    }
    // dist 被生成的 Rust 直接引用，构建并行时不能在 rustc 读取期间替换。
    let target = project.root.join("target");
    fs::create_dir_all(&target)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(target.join("front.lock"))?;
    lock.lock()?;
    Ok(Some(lock))
}

pub(crate) fn prepare(
    project: &Project,
    settings: &Path,
    mode: Mode,
) -> io::Result<Vec<web::Asset>> {
    if project.fronts.is_empty() {
        return Ok(Vec::new());
    }
    let mut mounted = match fs::read(settings) {
        Ok(bytes) => serde_json::from_slice::<Settings>(&bytes)
            .map_err(|error| io::Error::other(format!("{}: {error}", settings.display())))?
            .sites
            .into_values()
            .filter_map(|site| site.front.map(|mount| mount.component))
            .collect::<BTreeSet<_>>(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
        Err(error) => return Err(error),
    };
    let mut assets = Vec::new();
    for front in &project.fronts {
        let directory = match front {
            Front::Local(directory) | Front::Package(directory) => directory,
        };
        let component = directory
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        let selected = mounted.remove(component);
        let files = match (front, mode) {
            (Front::Local(_), Mode::Build) => build(directory, component, selected)?,
            (Front::Local(_), Mode::Run) if selected => {
                web::collect(component, &directory.join("src"))?
            }
            (Front::Package(_), _) if selected => web::collect(component, &directory.join("dist"))?,
            _ => continue,
        };
        assets.extend(files);
    }
    if let Some(component) = mounted.first() {
        return Err(io::Error::other(format!(
            "{component}: mounted front does not exist"
        )));
    }
    assets.sort_by(|a, b| (&a.component, &a.name).cmp(&(&b.component, &b.name)));
    Ok(assets)
}

fn build(directory: &Path, component: &str, selected: bool) -> io::Result<Vec<web::Asset>> {
    let source = directory.join("src");
    let output = directory.join("dist");
    let script = directory.join("build");
    let stage = tempfile::tempdir_in(directory)?;
    match fs::symlink_metadata(&script) {
        Ok(info) if info.is_file() => {
            require_directory(&source)?;
            let status = Command::new(&script)
                .arg(stage.path())
                .current_dir(directory)
                .status()
                .map_err(|error| io::Error::other(format!("{}: {error}", script.display())))?;
            if !status.success() {
                return Err(io::Error::other(format!("{}: {status}", script.display())));
            }
        }
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{} must be a regular executable file",
                script.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            for asset in web::collect(component, &source)? {
                let destination = stage.path().join(asset.name);
                fs::create_dir_all(destination.parent().unwrap())?;
                fs::copy(asset.path, &destination)?;
            }
        }
        Err(error) => return Err(error),
    }
    let mut files = if selected {
        web::collect(component, stage.path())?
    } else {
        if fs::read_dir(stage.path())?.next().transpose()?.is_none() {
            return Err(io::Error::other(format!(
                "{}: front build produced no files",
                directory.display()
            )));
        }
        Vec::new()
    };
    match fs::symlink_metadata(&output) {
        Ok(info) if info.is_dir() => {
            rustix::fs::renameat_with(
                rustix::fs::CWD,
                stage.path(),
                rustix::fs::CWD,
                &output,
                rustix::fs::RenameFlags::EXCHANGE,
            )?;
            stage.close()?;
        }
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{} must be a real directory",
                output.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => fs::rename(stage.path(), &output)?,
        Err(error) => return Err(error),
    }
    for file in &mut files {
        file.path = output.join(&file.name);
    }
    Ok(files)
}

pub(super) fn require_directory(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| io::Error::other(format!("{}: {error}", path.display())))?;
    if !metadata.is_dir() {
        return Err(io::Error::other(format!(
            "{} must be a real directory",
            path.display()
        )));
    }
    Ok(())
}
