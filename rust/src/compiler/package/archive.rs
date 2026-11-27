//! 库保留每个 ZIP 条目并校验解压与 CRC；这里只检查组件归属和资源预算。
use super::*;
use rawzip::{CompressionMethod, ZipArchive};
use std::io::Read;

pub(super) fn files(bytes: &[u8], owner: &str) -> Result<Files> {
    let zip = ZipArchive::from_slice(bytes)?;
    let mut entries = zip.entries();
    let mut files = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut directories = BTreeSet::new();
    let mut total = 0;
    while let Some(entry) = entries.next_entry()? {
        if names.len() >= 65_536 {
            return Err("Package exceeds 65,536 archive entries".into());
        }
        let raw = entry.file_path();
        let raw = std::str::from_utf8(raw.as_ref())?;
        let path = raw.strip_suffix('/').unwrap_or(raw);
        relative(path)?;
        if !names.insert(path.to_owned()) {
            return Err(format!("Package repeats path {path}").into());
        }
        let directory = entry.is_dir();
        let mode = entry.mode().value() & 0o170000;
        if entry.flags().is_encrypted()
            || !matches!(
                (directory, mode),
                (_, 0) | (true, 0o040000) | (false, 0o100000)
            )
        {
            return Err("Package contains an encrypted or special entry".into());
        }
        let module = format!("module/{owner}");
        let worker = format!("worker/{owner}");
        if !(path == "dever-package.json" && !directory
            || [module.as_str(), worker.as_str()]
                .iter()
                .any(|root| path.starts_with(&format!("{root}/")) || directory && path == *root)
            || directory && matches!(path, "module" | "worker"))
        {
            return Err(format!("Package contains unowned path {path}").into());
        }
        if !directory && directories.contains(path) {
            return Err("Package has a file/directory collision".into());
        }
        let mut parent = path;
        while let Some((next, _)) = parent.rsplit_once('/') {
            if files.contains_key(next) {
                return Err("Package has a file/directory collision".into());
            }
            directories.insert(next.to_owned());
            parent = next;
        }
        if entry.uncompressed_size_hint() > EXPANDED_LIMIT - total
            || directory && entry.uncompressed_size_hint() != 0
        {
            return Err("Package exceeds its expanded-byte budget".into());
        }
        let mut content = Vec::new();
        let local = zip.get_entry(entry.wayfinder())?;
        match entry.compression_method() {
            CompressionMethod::STORE => {
                local
                    .verifying_reader(local.data())
                    .take(entry.uncompressed_size_hint() + 1)
                    .read_to_end(&mut content)?;
            }
            CompressionMethod::DEFLATE => {
                local
                    .verifying_reader(flate2::bufread::DeflateDecoder::new(local.data()))
                    .take(entry.uncompressed_size_hint() + 1)
                    .read_to_end(&mut content)?;
            }
            _ => return Err("Package supports stored or deflated ZIP entries".into()),
        }
        if content.len() as u64 != entry.uncompressed_size_hint() {
            return Err("Package entry size differs from its directory".into());
        }
        total += entry.uncompressed_size_hint();
        if directory {
            directories.insert(path.to_owned());
        } else {
            files.insert(
                path.to_owned(),
                File {
                    bytes: content,
                    executable: entry.mode().permissions() & 0o111 != 0,
                },
            );
        }
    }
    if names.len() as u64 != zip.entries_hint() {
        return Err("Package ZIP entry count differs from its directory".into());
    }
    Ok(files)
}

pub(super) fn is_source(path: &str) -> bool {
    path.starts_with("module/")
        && crate::compiler::project::is_source(Path::new(path))
        && path.split('/').nth(2) != Some("front")
}

pub(super) fn manifest(
    files: &mut Files,
    package: &str,
    version: &str,
) -> Result<(Manifest, String)> {
    let bytes = files
        .remove("dever-package.json")
        .ok_or("Package lacks dever-package.json")?;
    let manifest: Manifest = decode(&bytes.bytes)?;
    if manifest.format != "dever-package-v1"
        || manifest.name != package
        || manifest.version != version
    {
        return Err("Package manifest identity differs from its release".into());
    }
    for (dependency, requirement) in &manifest.dependencies {
        name(dependency)?;
        requirement.parse::<Range>()?;
    }
    if !files.keys().any(|name| is_source(name)) {
        return Err("Package has no Dever source".into());
    }
    Ok((manifest, digest(&bytes.bytes)))
}
