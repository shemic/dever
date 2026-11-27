//! 普通加载完全离线；锁、配置、摘要及本地组件冲突在一个入口核对。
use super::*;
use store::Store;

// 所有包都必须通过校验；只为调用方需要的包保留解压内容。
pub(super) fn verified<'a>(
    root: &Path,
    lock: &'a Lock,
    store: &Store,
    retain_files: impl Fn(&Package) -> bool,
) -> Result<Vec<(&'a Package, Files)>> {
    let versions = lock
        .packages
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect::<BTreeMap<_, _>>();
    let mut packages = Vec::new();
    let mut total = 0u64;
    for package in &lock.packages {
        for directory in ["module", "worker"] {
            match fs::symlink_metadata(root.join(directory).join(&package.name)) {
                Ok(_) => {
                    return Err(format!(
                        "Package {} conflicts with local {directory} component",
                        package.name
                    )
                    .into());
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let bytes = store.get(package)?.ok_or_else(|| {
            format!(
                "Package {} is not cached; run dever lib install",
                package.name
            )
        })?;
        let mut files = archive::files(&bytes, &package.name)?;
        let (manifest, sha256) = archive::manifest(&mut files, &package.name, &package.version)?;
        if sha256 != package.manifest_sha256 {
            return Err("Package manifest digest differs from lock".into());
        }
        let mut closure_matches = manifest.dependencies.len() == package.dependencies.len();
        for (name, range) in &manifest.dependencies {
            let version = versions
                .get(name.as_str())
                .ok_or("Package dependency is missing from lock")?;
            if !range
                .parse::<Range>()?
                .satisfies(&version.parse::<Version>()?)
            {
                return Err("Package dependency does not satisfy its manifest".into());
            }
            closure_matches &= package.dependencies.get(name).map(String::as_str) == Some(*version);
        }
        if !closure_matches {
            return Err("Package dependency closure differs from lock".into());
        }
        total += files
            .values()
            .map(|file| file.bytes.len() as u64)
            .sum::<u64>();
        if total > 1024 * 1024 * 1024 {
            return Err("Package closure exceeds 1 GiB expanded bytes".into());
        }
        if retain_files(package) {
            packages.push((package, files));
        }
    }
    Ok(packages)
}

pub(crate) fn sources(
    root: &Path,
    fronts: &mut Vec<crate::compiler::project::front::Front>,
) -> Result<Option<Vec<(PathBuf, crate::compiler::project::Module)>>> {
    let _guard = match fs::File::open(root.join("target/package.lock")) {
        Ok(file) => {
            file.lock_shared()?;
            Some(file)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let Some(config) = config::Config::read(root)? else {
        let lock = read_lock(root)?;
        if !lock.registry.is_empty() || !lock.roots.is_empty() || !lock.packages.is_empty() {
            return Err("dever.lock requires its Package configuration".into());
        }
        return Ok(None);
    };
    let lock = config::lock(root, &config)?;
    let store = Store::user()?;
    let packages = verified(root, &lock, &store, |_| true)?;
    let mut sources = Vec::new();
    for (package, files) in packages {
        let directory = store.materialize(package, &files)?;
        let front = directory.join("module").join(&package.name).join("front");
        if front.join("dist").is_dir() {
            fronts.push(crate::compiler::project::front::Front::Package(front));
        }
        for path in files.keys().filter(|path| archive::is_source(path)) {
            sources.push((directory.join(path), module(path)?));
        }
    }
    Ok(Some(sources))
}

fn module(path: &str) -> Result<crate::compiler::project::Module> {
    use crate::compiler::project::{Module, Role};
    let parts = path.split('/').collect::<Vec<_>>();
    if parts.len() < 4 || !crate::syntax::names::snake(parts[2]) {
        return Err("Package source requires module/component/domain/role".into());
    }
    let role_name = if parts.len() == 4 {
        parts[3].rsplit_once('.').unwrap().0
    } else {
        parts[3]
    };
    let role = Role::directory(role_name).ok_or("unknown Package source role")?;
    if parts.len() == 4 && (role.requires_directory() || path.ends_with(".dv")) {
        let hint = crate::compiler::project::role_source_hint(role_name, parts[2]);
        return Err(format!("{path}: {hint}").into());
    }
    if parts.len() > 5 && role != Role::Api {
        return Err("only API source topics may have nested directories".into());
    }
    let topic = if parts.len() > 4 {
        let topic = parts[4..].join(".");
        role.source_topic(topic.rsplit_once('.').unwrap().0, parts[2], Path::new(path))
    } else {
        None
    };
    Ok(Module {
        standalone: false,
        component: parts[1].into(),
        domain: parts[2].into(),
        role,
        topic,
    })
}
