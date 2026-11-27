//! 原生依赖锁由官方工具维护；Dever 只记录摘要并生成 Port 到 SDK 的入口。
mod assets;
mod go;
pub(crate) mod image;
mod npm;
mod pip;
mod resources;
mod tools;
use crate::compiler::{
    files,
    model::{Body, Builtin, ExpressionKind, Program},
    project::{self, Project},
};
use crate::syntax::source::Source;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeLock {
    ecosystem: String,
    requested: Vec<String>,
    files: BTreeMap<String, String>,
}

pub(crate) struct Artifact {
    pub executable: PathBuf,
    pub resources: Option<PathBuf>,
    pub arguments: Vec<String>,
    pub libraries: BTreeMap<String, PathBuf>,
    pub python_home: Option<String>,
}

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn install(root: &Path) -> Result<String> {
    let project = Project::load(root)?;
    if !project.diagnostics.is_empty() {
        return Err("fix project diagnostics before installing external dependencies".into());
    }
    let program = crate::compiler::check::program::check(&project.declarations, &project.modules)
        .map_err(|error| error.render(&project.sources[error.span.source]))?;
    let root = project.root.as_path();
    let guard = super::package::open_project_lock(root)?;
    guard.lock()?;
    let mut lock = super::package::read_lock(root)?;
    let mut changes = Vec::new();
    let mut seen = BTreeMap::new();
    let mut directories = BTreeMap::new();
    let mut pending = Vec::new();
    for (entry, contract, source) in workers(&program, &project.sources) {
        if contract["ecosystem"] == "exec" {
            continue;
        }
        let path = project::external::path(source, entry).canonicalize()?;
        if !path.starts_with(project::external::path(source, "").canonicalize()?) {
            return Err("external source symlink escapes its domain".into());
        }
        let base = super::package::source_root(root, &path, &lock)?;
        let key = path
            .strip_prefix(&base)?
            .to_str()
            .ok_or("external path must be UTF-8")?
            .to_owned();
        let libraries: Vec<String> = serde_json::from_value(contract["libraries"].clone())?;
        let identity = (contract["ecosystem"].clone(), libraries.clone());
        if let Some(previous) =
            directories.insert(path.parent().unwrap().to_owned(), identity.clone())
            && previous != identity
        {
            return Err(
                "external adapters sharing a native lock directory have different dependencies"
                    .into(),
            );
        }
        let source_identity = (identity, contract["files"].clone());
        if let Some(previous) = seen.insert(key.clone(), source_identity.clone()) {
            if previous != source_identity {
                return Err(
                    format!("external adapters sharing {key} have different dependencies").into(),
                );
            }
            continue;
        }
        pending.push((path, base, key, contract, libraries));
    }
    // 全部声明先核对，冲突不能在下载或写入原生锁之后才暴露。
    image::install(&program, &project.sources)?;
    for (path, base, key, contract, libraries) in pending {
        let packaged = base != root;
        let previous = if packaged {
            Some(receipt(&base, &path, &contract)?)
        } else {
            lock.external.get(&key).cloned()
        };
        let native = match contract["ecosystem"].as_str().unwrap() {
            "go" => go::resolve(&path, &contract, previous.as_ref())?,
            "npm" => npm::resolve(&path, &contract, previous.as_ref())?,
            "pip" => pip::resolve(&path, &contract, previous.as_ref())?,
            _ => unreachable!("checked external ecosystem"),
        };
        let mut receipt = NativeLock {
            ecosystem: contract["ecosystem"].as_str().unwrap().into(),
            requested: libraries,
            files: BTreeMap::new(),
        };
        for (path, bytes) in native {
            receipt.files.insert(
                path.strip_prefix(&base)?
                    .to_str()
                    .ok_or("native lock path must be UTF-8")?
                    .into(),
                sha(&bytes),
            );
            if packaged {
                if fs::read(&path)? != bytes {
                    return Err("Package native lock differs from its declaration; publish a corrected Package".into());
                }
            } else {
                changes.push((path, bytes));
            }
        }
        lock.external.insert(key, receipt);
    }
    if !seen.is_empty() || !lock.external.is_empty() {
        // 删除声明对应的旧 receipt，不删除开发者的源码或原生锁文件。
        lock.external.retain(|entry, _| seen.contains_key(entry));
        changes.push((root.join("dever.lock"), serde_json::to_vec_pretty(&lock)?));
        publish(changes)?;
    }
    Ok(format!(
        "{} external native dependencies prepared",
        seen.len()
    ))
}

fn workers<'a>(
    program: &'a Program,
    sources: &'a [Source],
) -> Vec<(&'a str, serde_json::Value, &'a Source)> {
    let mut result = Vec::new();
    for function in &program.functions {
        let Body::Statements { statements, .. } = &function.body else {
            continue;
        };
        for statement in statements {
            let value = statement.value();
            if let ExpressionKind::Builtin(
                Builtin::Worker {
                    entry, contract, ..
                },
                _,
            ) = &value.kind
            {
                result.push((
                    entry.as_str(),
                    serde_json::from_str(contract).expect("checked Worker manifest"),
                    &sources[value.span.source],
                ));
            }
        }
    }
    result
}

pub(crate) fn build(
    root: &Path,
    directory: &Path,
    source: &Path,
    contract: &serde_json::Value,
    target: super::build::Target,
) -> Result<Artifact> {
    if target != super::build::Target::host()? && contract["ecosystem"] != "go" {
        return Err("npm/Python Workers must be built on the target host with its locked native dependencies".into());
    }
    let guard = super::package::open_project_lock(root)?;
    guard.lock_shared()?;
    let lock = super::package::read_lock(root)?;
    let base = super::package::source_root(root, source, &lock)?;
    let key = source
        .strip_prefix(&base)?
        .to_str()
        .ok_or("external path must be UTF-8")?;
    let receipt = lock
        .external
        .get(key)
        .ok_or("external dependency is not locked; run dever lib install")?;
    let requested: Vec<String> = serde_json::from_value(contract["libraries"].clone())?;
    if receipt.ecosystem != contract["ecosystem"] || receipt.requested != requested {
        return Err("external declaration differs from dever.lock; run dever lib install".into());
    }
    let names = lock_names(&receipt.ecosystem);
    if receipt.files.len() != names.len() {
        return Err("native dependency lock is incomplete".into());
    }
    for name in names {
        let path = source.parent().unwrap().join(name);
        let key = path
            .strip_prefix(&base)?
            .to_str()
            .ok_or("native lock path must be UTF-8")?;
        if receipt.files.get(key) != Some(&sha(&fs::read(&path)?)) {
            return Err("native dependency lock digest mismatch; restore the locked files".into());
        }
    }
    match receipt.ecosystem.as_str() {
        "go" => Ok(Artifact {
            executable: go::build(directory, source, contract, target)?,
            resources: None,
            arguments: Vec::new(),
            libraries: BTreeMap::new(),
            python_home: None,
        }),
        "npm" => npm::build(directory, source, contract),
        "pip" => pip::build(directory, source, contract),
        _ => unreachable!("checked external ecosystem"),
    }
}

fn lock_names(ecosystem: &str) -> [&'static str; 2] {
    match ecosystem {
        "go" => ["go.mod", "go.sum"],
        "npm" => ["package.json", "package-lock.json"],
        "pip" => ["pyproject.toml", "uv.lock"],
        _ => unreachable!("checked external ecosystem"),
    }
}

fn receipt(root: &Path, source: &Path, contract: &serde_json::Value) -> Result<NativeLock> {
    let ecosystem = contract["ecosystem"].as_str().unwrap();
    let mut files = BTreeMap::new();
    for name in lock_names(ecosystem) {
        let path = source.parent().unwrap().join(name);
        files.insert(
            path.strip_prefix(root)?
                .to_str()
                .ok_or("native lock path must be UTF-8")?
                .into(),
            sha(&fs::read(&path)?),
        );
    }
    Ok(NativeLock {
        ecosystem: ecosystem.into(),
        requested: serde_json::from_value(contract["libraries"].clone())?,
        files,
    })
}

fn run(command: &mut Command) -> Result<()> {
    let output = command.output()?;
    if !output.status.success() {
        return Err(format!(
            "external tool failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    Ok(())
}

fn publish(changes: Vec<(PathBuf, Vec<u8>)>) -> Result<()> {
    let mut unique = BTreeMap::new();
    let mut prepared = Vec::new();
    for (path, bytes) in changes {
        if let Some(prior) = unique.insert(path.clone(), sha(&bytes)) {
            if prior != sha(&bytes) {
                return Err(
                    "external adapters sharing a native lock directory have different dependencies"
                        .into(),
                );
            }
            continue;
        }
        let before = match fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        prepared.push((path, bytes, before));
    }
    let mut previous: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
    for (path, bytes, before) in prepared {
        if let Err(error) = files::write(&path, &bytes) {
            let mut message = error.to_string();
            for (path, bytes) in previous.into_iter().rev() {
                let restored = match bytes {
                    Some(bytes) => files::write(&path, &bytes).map(|_| ()),
                    None => fs::remove_file(&path).map_err(Into::into),
                };
                if let Err(error) = restored {
                    message.push_str(&format!("; restoring {}: {error}", path.display()));
                }
            }
            return Err(message.into());
        }
        previous.push((path, before));
    }
    Ok(())
}
