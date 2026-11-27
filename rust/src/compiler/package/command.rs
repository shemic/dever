//! 显式命令才联网或修改请求；完成全部验证后发布配置和锁。
use super::*;
use config::Config;
use std::io::Write;
use store::{Registry, Store};

pub fn execute(
    operation: &str,
    root: &Path,
    specs: &[String],
    output: Option<&Path>,
) -> Result<String> {
    let root = root.canonicalize()?;
    let guard = open_project_lock(&root)?;
    guard.lock()?;
    let mut config =
        Config::read(&root)?.ok_or("configure setting.json.package with registry and use first")?;
    let store = Store::user()?;
    if operation == "export" {
        let [name, relative] = specs else {
            return Err("package export requires a Package name and resource directory".into());
        };
        super::name(name)?;
        super::relative(relative)?;
        let output = output.ok_or("package export requires --output <new-directory>")?;
        let output = std::path::absolute(output)?;
        let lock = config::lock(&root, &config)?;
        let (package, files) = load::verified(&root, &lock, &store, |p| p.name == *name)?
            .pop()
            .ok_or("Package is not locked")?;
        let prefix = format!("module/{name}/{relative}/");
        let files = files
            .iter()
            .filter_map(|(path, bytes)| path.strip_prefix(&prefix).map(|path| (path, bytes)))
            .collect::<Vec<_>>();
        if files.is_empty() {
            return Err("Package resource directory is missing or empty".into());
        }
        store::publish_directory(files.iter().copied(), &output)?;
        return Ok(serde_json::to_string(&serde_json::json!({
            "package": package.name, "version": package.version,
            "sha256": package.sha256, "manifest_sha256": package.manifest_sha256,
            "prefix": prefix,
            "files": files.iter().map(|(path,file)| serde_json::json!({"path": path, "bytes": file.bytes.len(), "sha256": digest(&file.bytes)})).collect::<Vec<_>>()
        }))?);
    }
    if output.is_some() {
        return Err("--output belongs to package export".into());
    }
    if matches!(operation, "list" | "doctor" | "install") {
        if !specs.is_empty() {
            return Err("package list/doctor and lib install do not accept specs".into());
        }
        let lock = config::lock(&root, &config)?;
        if operation == "install" {
            let registry = Registry::new(&lock.registry)?;
            for package in &lock.packages {
                if store.get(package)?.is_none() {
                    let bytes = registry.get(
                        &format!("v1/packages/{}/{}.zip", package.name, package.version),
                        package.bytes,
                    )?;
                    store::verify(&bytes, &package.sha256, package.bytes)?;
                    store.put(&bytes)?;
                }
            }
        }
        load::verified(&root, &lock, &store, |_| false)?;
        return Ok(if operation == "list" {
            lock.packages
                .iter()
                .map(|p| format!("{}@{}", p.name, p.version))
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            format!("{} locked Packages verified", lock.packages.len())
        });
    }
    if !matches!(operation, "add" | "update" | "remove") {
        return Err(format!("unknown package command {operation}").into());
    }
    let previous = if operation == "remove" {
        Some(config::lock(&root, &config)?)
    } else {
        None
    };
    config.select(operation, specs)?;
    let mut lock = if let Some(mut lock) = previous {
        load::verified(&root, &lock, &store, |_| false)?;
        let by_name = lock
            .packages
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    p.dependencies.keys().cloned().collect::<Vec<_>>(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let mut keep = BTreeSet::new();
        let mut pending = config.roots.keys().cloned().collect::<Vec<_>>();
        while let Some(name) = pending.pop() {
            if keep.insert(name.clone()) {
                pending.extend(by_name[&name].iter().cloned());
            }
        }
        lock.packages.retain(|package| keep.contains(&package.name));
        lock.roots = config.roots.clone();
        lock
    } else {
        resolve::resolve(&config, &store, &Registry::new(&config.registry)?)?
    };
    lock.external = read_lock(&root)?.external;
    config::validate(&lock, &config)?;
    load::verified(&root, &lock, &store, |_| false)?;
    publish(&root, &config, &lock)?;
    Ok(format!("locked {} Packages", lock.packages.len()))
}

fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let mut temporary = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    Ok(temporary)
}
pub(super) fn publish(root: &Path, config: &Config, lock: &Lock) -> Result<()> {
    let path = root.join("config/setting.json");
    let after = serde_json::to_vec_pretty(&config.document)?;
    let settings = stage(&path, &after)?;
    let lock_path = root.join("dever.lock");
    let locked = stage(&lock_path, &serde_json::to_vec_pretty(lock)?)?;
    let restore = stage(&path, &config.before)?;
    if fs::read(&path)? != config.before {
        return Err("Package configuration changed during resolution".into());
    }
    settings.persist(&path)?;
    if let Err(error) = locked.persist(&lock_path) {
        restore
            .persist(&path)
            .map_err(|rollback| format!("{error}; restoring Package configuration: {rollback}"))?;
        return Err(error.into());
    }
    fs::File::open(root)?.sync_all()?;
    fs::File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}
