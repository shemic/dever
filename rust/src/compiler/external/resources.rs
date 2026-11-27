//! 运行资源使用成熟 tar/gzip，ELF 扩展的依赖仍由 lddtree 分析。
use super::*;
use std::collections::BTreeSet;
pub(super) fn archive(
    root: &Path,
    destination: &Path,
    library_paths: &[PathBuf],
) -> Result<(Vec<u8>, BTreeMap<String, PathBuf>)> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut archive = tar::Builder::new(gzip);
    archive.mode(tar::HeaderMode::Deterministic);
    archive.follow_symlinks(false);
    let mut pending = vec![root.to_owned()];
    let mut libraries = BTreeMap::new();
    let mut snapshots: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    while let Some(directory) = pending.pop() {
        let mut entries = fs::read_dir(&directory)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink()
                && (fs::read_link(&path)?.is_absolute() || !path.canonicalize()?.starts_with(root))
            {
                return Err(
                    format!("external runtime link is not portable: {}", path.display()).into(),
                );
            }
            if kind.is_dir() {
                pending.push(path.clone());
            } else if !kind.is_file() && !kind.is_symlink() {
                return Err("external runtime contains a special file".into());
            }
            if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension == "node" || extension == "so")
            {
                let bytes = fs::read(&path)?;
                // npm 包可能同时携带其他操作系统/架构的预编译件；只分析当前目标的 ELF。
                if let goblin::Object::Elf(elf) = goblin::Object::parse(&bytes)?
                    && elf.header.e_machine
                        == if std::env::consts::ARCH == "x86_64" {
                            goblin::elf::header::EM_X86_64
                        } else {
                            goblin::elf::header::EM_AARCH64
                        }
                {
                    for (name, source) in dependencies(&path, root, library_paths)? {
                        let target = match snapshots.entry(source) {
                            std::collections::btree_map::Entry::Occupied(entry) => {
                                entry.get().clone()
                            }
                            std::collections::btree_map::Entry::Vacant(entry) => {
                                let bytes = fs::read(entry.key())?;
                                let target = destination.join("libraries").join(sha(&bytes));
                                files::write(&target, &bytes)?;
                                entry.insert(target).clone()
                            }
                        };
                        if let Some(previous) = libraries.insert(name.clone(), target.clone())
                            && previous != target
                        {
                            return Err(format!(
                                "external native libraries have conflicting SONAMEs: {name}"
                            )
                            .into());
                        }
                    }
                }
            }
            archive.append_path_with_name(
                &path,
                Path::new("resources").join(path.strip_prefix(root)?),
            )?;
        }
    }
    Ok((archive.into_inner()?.finish()?, libraries))
}

/// lddtree 展开 RPATH 的 ORIGIN，但不展开 DT_NEEDED 的 ORIGIN。
/// 这里仅补这一种实际存在于 Python 发行包的引用，其余 ELF 分析仍交给库。
fn dependencies(
    binary: &Path,
    root: &Path,
    library_paths: &[PathBuf],
) -> Result<Vec<(String, PathBuf)>> {
    let mut pending = vec![binary.to_owned()];
    let mut visited = BTreeSet::new();
    let mut result = Vec::new();
    while let Some(binary) = pending.pop() {
        if !visited.insert(binary.clone()) {
            continue;
        }
        let tree = lddtree::DependencyAnalyzer::default()
            .library_paths(library_paths.to_vec())
            .analyze(&binary)?;
        for (name, library) in &tree.libraries {
            if let Some(relative) = name
                .strip_prefix("$ORIGIN/")
                .or_else(|| name.strip_prefix("${ORIGIN}/"))
            {
                let importers = std::iter::once((&binary, &tree.needed)).chain(
                    tree.libraries.values().filter_map(|library| {
                        library
                            .realpath
                            .as_ref()
                            .map(|path| (path, &library.needed))
                    }),
                );
                for (importer, _) in importers.filter(|(_, needed)| needed.contains(name)) {
                    let path = importer.parent().unwrap().join(relative).canonicalize()?;
                    if !path.starts_with(root) {
                        return Err(format!(
                            "relative ELF dependency escapes its runtime resources: {name}"
                        )
                        .into());
                    }
                    result.push((
                        path.file_name()
                            .unwrap()
                            .to_str()
                            .ok_or("ELF library filename must be UTF-8")?
                            .into(),
                        path.clone(),
                    ));
                    pending.push(path);
                }
            } else {
                let path = library.realpath.clone().ok_or_else(|| {
                    format!(
                        "external native library not found: {name} (required by {})",
                        binary.display()
                    )
                })?;
                result.push((name.clone(), path));
            }
        }
    }
    Ok(result)
}
