//! ELF 依赖解析交给 lddtree；构建时固定资源快照，运行时不搜索构建机器的库。
use super::*;
use crate::compiler::{
    model::{Body, Builtin, ExpressionKind},
    project::external,
};
use crate::syntax::source::Source;
use std::{collections::BTreeSet, os::unix::fs::PermissionsExt};

#[derive(Default)]
pub(super) struct Assets {
    pub commands: bool,
    pub workers: bool,
    pub source: String,
}

pub(super) fn prepare(
    root: &Path,
    directory: &Path,
    program: &Program,
    sources: &[Source],
    target: Target,
) -> Result<Assets> {
    let mut assets = Assets::default();
    let mut emitted = BTreeSet::new();
    let mut entries = Vec::new();
    for function in &program.functions {
        let Body::Statements { statements, .. } = &function.body else {
            continue;
        };
        for statement in statements {
            let value = statement.value();
            let (entry, worker) = match &value.kind {
                ExpressionKind::Builtin(Builtin::Command { entry, .. }, _) => {
                    assets.commands = true;
                    (entry, None)
                }
                ExpressionKind::Builtin(
                    Builtin::Worker {
                        entry, contract, ..
                    },
                    _,
                ) => {
                    assets.workers = true;
                    (entry, Some(contract))
                }
                _ => continue,
            };
            let source = &sources[value.span.source];
            let symbol = external::symbol(source, entry);
            // 同一 external 声明可以为多个 Port 函数生成实现，它们共用资产。
            if !emitted.insert(symbol.clone()) {
                continue;
            }
            let contract = worker
                .map(|contract| serde_json::from_str::<serde_json::Value>(contract))
                .transpose()?
                .filter(|contract| contract["ecosystem"] != "exec");
            let file = external::path(source, entry).canonicalize()?;
            let domain = external::path(source, "").canonicalize()?;
            validate(&file, &domain, contract.is_some(), target)?;
            entries.push((symbol, file, contract));
        }
    }
    let mut resources = BTreeMap::new();
    for (symbol, mut file, contract) in entries {
        let mut archive = "None".to_owned();
        let mut arguments = Vec::new();
        let mut native_libraries = BTreeMap::new();
        let mut python_home = None;
        if let Some(contract) = contract {
            let artifact = crate::compiler::external::build(
                root,
                &directory.join("native").join(&symbol),
                &file,
                &contract,
                target,
            )?;
            file = artifact.executable;
            arguments = artifact.arguments;
            native_libraries = artifact.libraries;
            python_home = artifact.python_home;
            if let Some(path) = artifact.resources {
                let path = snapshot(directory, &path, &mut resources)?;
                archive = format!("Some(include_bytes!({path:?}))");
            }
        }
        let tree = lddtree::DependencyAnalyzer::default().analyze(&file)?;
        let mut libraries = BTreeMap::new();
        for (name, library) in tree.libraries {
            // 带斜杠的 DT_NEEDED 由 loader 按原路径打开，不能伪称可搬移。
            if Path::new(&name).file_name().and_then(|v| v.to_str()) != Some(&name) {
                return Err(
                    format!("external library must use a relocatable SONAME: {name}").into(),
                );
            }
            let path = library.realpath.ok_or_else(|| {
                format!(
                    "external library not found: {name} (required by {})",
                    file.display()
                )
            })?;
            libraries.insert(name, snapshot(directory, &path, &mut resources)?);
        }
        for (name, path) in native_libraries {
            if Path::new(&name).file_name().and_then(|v| v.to_str()) != Some(&name) {
                return Err(
                    format!("external library must use a relocatable SONAME: {name}").into(),
                );
            }
            let path = snapshot(directory, &path, &mut resources)?;
            if let Some(previous) = libraries.insert(name.clone(), path.clone())
                && previous != path
            {
                return Err(format!("external libraries have conflicting SONAMEs: {name}").into());
            }
        }
        let loader = match tree.interpreter {
            None if libraries.is_empty() => "None".to_owned(),
            None => return Err("dynamic external executable has no interpreter".into()),
            Some(path) => {
                let path = Path::new(&path);
                let name = path.file_name().unwrap().to_string_lossy();
                if !(name.starts_with("ld-linux-") || name.starts_with("ld-musl-")) {
                    return Err(format!(
                        "unsupported external ELF interpreter: {}",
                        path.display()
                    )
                    .into());
                }
                let bytes = snapshot(directory, path, &mut resources)?;
                let (relocated, offset, capacity) = crate::compiler::external::image::relocate(
                    &file,
                    &directory.join("images").join(&symbol),
                )?;
                file = relocated;
                format!("Some(({offset},{capacity},include_bytes!({bytes:?})))")
            }
        };
        let main = snapshot(directory, &file, &mut resources)?;
        write!(assets.source, "static {symbol}: dever_runtime::process::Image = dever_runtime::process::Image {{ key:{symbol:?}, executable:include_bytes!({main:?}), loader:{loader}, libraries:&[").unwrap();
        for (name, path) in libraries {
            write!(assets.source, "({name:?},include_bytes!({path:?})),").unwrap();
        }
        writeln!(
            assets.source,
            "],resources:{archive},arguments:&{arguments:?},python_home:{python_home:?} }};"
        )
        .unwrap();
    }
    if !emitted.is_empty() {
        super::super::files::write(
            &directory.join("external-resources.json"),
            &serde_json::to_vec_pretty(&resources)?,
        )?;
    }
    Ok(assets)
}

fn validate(file: &Path, domain: &Path, native: bool, target: Target) -> Result<()> {
    if !file.starts_with(domain) {
        return Err("external executable symlink escapes its domain".into());
    }
    let metadata = fs::metadata(file)?;
    if native {
        if !metadata.is_file() {
            return Err("external native entry must be a regular source file".into());
        }
        return Ok(());
    }
    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Err("external command requires an executable regular ELF file".into());
    }
    let bytes = fs::read(file)?;
    let elf = goblin::elf::Elf::parse(&bytes)?;
    if !elf.is_64
        || !elf.little_endian
        || elf.header.e_machine != target.machine()
        || !matches!(
            elf.header.e_type,
            goblin::elf::header::ET_EXEC | goblin::elf::header::ET_DYN
        )
        || elf.entry == 0
    {
        return Err(format!(
            "external command is not an executable for {}: {}",
            target.arch(),
            file.display()
        )
        .into());
    }
    if target != Target::host()? && (elf.interpreter.is_some() || !elf.libraries.is_empty()) {
        return Err("cross-target external exec requires a static ELF; build dynamic Workers on the target host".into());
    }
    Ok(())
}

fn snapshot(
    directory: &Path,
    source: &Path,
    resources: &mut BTreeMap<PathBuf, String>,
) -> Result<PathBuf> {
    if let Some(digest) = resources.get(source) {
        return Ok(directory.join("external").join(digest));
    }
    let bytes = fs::read(source)?;
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let path = directory.join("external").join(&digest);
    super::super::files::write(&path, &bytes)?;
    resources.insert(source.to_owned(), digest);
    Ok(path)
}
